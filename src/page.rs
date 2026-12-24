//! `overview-me page`: a store markdown file (PR, codebase or feature overview)
//! as a standalone HTML page, for the browser or a Claude artifact.
//!
//! The page itself is `assets/overview.html` with `assets/styles/` and `assets/scripts/` inlined,
//! compiled in (see `assets/README.md`). It styles the markdown as a review
//! sheet, links `path:line` code spans to the forge with embedded code previews, draws
//! ```` ```picture ```` blocks as a row of icons, ```` ```example ```` blocks as cards and
//! ```` ```flow ```` blocks as lane diagrams (hovering a box traces its edges, clicking it shows
//! its file paths), and walks the reader through a diagram with an ```` ```explorer ```` block.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use serde_json::Value;

use crate::example;
use crate::explorer;
use crate::facts::{self, Changes};
use crate::git::Git;
use crate::limits::{self, over, wordy};
use crate::map::{ChangeMap, Risk, Site, read_json};
use crate::picture;
use crate::rules::Rules;
use crate::stop_line::{Source, has_name, stop_line};
use crate::validate::{is_numbered, is_sha};

const PREVIEW_BUDGET: usize = 8 * 1024 * 1024;
const DIFF_BUDGET: usize = 4 * 1024 * 1024;
/// With `PREVIEW_BUDGET` and `DIFF_BUDGET`, keeps a page under the 16 MiB a Claude artifact holds.
const IMAGE_BUDGET: usize = 2 * 1024 * 1024;
/// Picture files an example card can show: extension, media type, and the bytes one starts with.
const IMAGE_TYPES: [(&str, &str, &[u8]); 6] = [
    ("gif", "image/gif", b"GIF8"),
    ("jpeg", "image/jpeg", b"\xFF\xD8\xFF"),
    ("jpg", "image/jpeg", b"\xFF\xD8\xFF"),
    ("png", "image/png", b"\x89PNG\r\n\x1A\n"),
    ("svg", "image/svg+xml", b"<"),
    ("webp", "image/webp", b"RIFF"),
];
const TEMPLATE: &str = include_str!("../assets/overview.html");
/// The page stylesheet, in cascade order.
const STYLE: &str = concat!(
    include_str!("../assets/styles/tokens.css"),
    include_str!("../assets/themes/catppuccin.css"),
    include_str!("../assets/themes/dracula.css"),
    include_str!("../assets/themes/gruvbox.css"),
    include_str!("../assets/themes/nord.css"),
    include_str!("../assets/themes/one-dark.css"),
    include_str!("../assets/themes/rose-pine.css"),
    include_str!("../assets/themes/solarized.css"),
    include_str!("../assets/themes/tokyo-night.css"),
    include_str!("../assets/styles/base.css"),
    include_str!("../assets/styles/lists.css"),
    include_str!("../assets/styles/tables.css"),
    include_str!("../assets/styles/compare.css"),
    include_str!("../assets/styles/picture.css"),
    include_str!("../assets/styles/example.css"),
    include_str!("../assets/styles/flow.css"),
    include_str!("../assets/styles/explorer.css"),
    include_str!("../assets/styles/toc.css"),
    include_str!("../assets/styles/panel.css"),
    include_str!("../assets/styles/buttons.css"),
    include_str!("../assets/styles/code.css"),
);
/// The page script: parts of one module scope, in run order.
const SCRIPT: &str = concat!(
    include_str!("../assets/scripts/core.js"),
    "/* The icons in ICONS are from Lucide.\n",
    include_str!("../assets/icons.LICENSE"),
    "*/\nconst ICONS = ",
    include_str!("../assets/icons.json"),
    ";\n",
    include_str!("../assets/scripts/picture.js"),
    include_str!("../assets/scripts/example.js"),
    include_str!("../assets/scripts/explorer.js"),
    include_str!("../assets/scripts/header.js"),
    include_str!("../assets/scripts/sections.js"),
    include_str!("../assets/scripts/toc.js"),
    include_str!("../assets/scripts/compare.js"),
    include_str!("../assets/scripts/lists.js"),
    include_str!("../assets/scripts/tables.js"),
    include_str!("../assets/scripts/node-ids.js"),
    include_str!("../assets/scripts/forge.js"),
    include_str!("../assets/scripts/icons.js"),
    include_str!("../assets/scripts/palette.js"),
    include_str!("../assets/scripts/theme.js"),
    include_str!("../assets/scripts/copy.js"),
    include_str!("../assets/scripts/prefs.js"),
    include_str!("../assets/scripts/panel-resize.js"),
    include_str!("../assets/scripts/side-panel.js"),
    include_str!("../assets/scripts/code-preview.js"),
    include_str!("../assets/scripts/references.js"),
    include_str!("../assets/scripts/flow.js"),
    include_str!("../assets/scripts/explorer-trace.js"),
    include_str!("../assets/scripts/mermaid.js"),
);

const NODE_KINDS: [&str; 4] = ["existing", "added", "removed", "store"];
const EDGE_STYLES: [&str; 3] = ["dashed", "added", "removed"];

pub(crate) fn header_sha(text: &str) -> Option<&str> {
    text.split_whitespace().skip_while(|w| *w != "sha").nth(1)
}

pub(crate) fn open(html: &Path) -> bool {
    if std::env::var_os("SSH_CONNECTION").is_some() {
        return false;
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::path::absolute(html).is_ok_and(|path| {
        Command::new(opener)
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// Writes the page for `md` to `out` (default: `md` with an `.html` extension) and returns it.
/// With `unpushed`, the head is not on the remote, so only references under Before (at the
/// map's base) link to the forge.
///
/// # Errors
/// When the page says more than `limits` allows or a ```` ```flow ````, ```` ```picture ````,
/// ```` ```example ```` or ```` ```explorer ```` block is invalid (every problem is listed), a theme
/// holds `</style`, or a file cannot be read or written.
pub fn run(
    git: &Git,
    rules: &Rules,
    md: &Path,
    out: Option<PathBuf>,
    unpushed: bool,
    themes: &[PathBuf],
) -> Result<PathBuf> {
    let themes = read_themes(themes)?;
    let text = std::fs::read_to_string(md).with_context(|| format!("reading {}", md.display()))?;
    let name = md.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let head = name.split('.').next().filter(|s| is_sha(s));
    let is_pr = head.is_some_and(|sha| name.strip_prefix(sha) == Some(".review.md"));
    // `<head>.review.md`, `<head>.md`: references point at head; Before ones at the map's base.
    let map: Option<Value> = match head {
        Some(sha) => match read_json(&md.with_file_name(format!("{sha}.json"))) {
            Ok(map) => Some(map),
            Err(err)
                if is_pr
                    && !err
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|err| err.kind() == ErrorKind::NotFound) =>
            {
                return Err(err);
            }
            Err(_) => None,
        },
        None => None,
    };
    let base = map
        .as_ref()
        .and_then(|v| v.get("base")?.as_str().map(str::to_owned));
    let node_ids: Option<HashSet<String>> = map.as_ref().map(|v| {
        v["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n["id"].as_str().map(str::to_owned))
            .collect()
    });
    let pr_map: Option<ChangeMap> = map
        .filter(|_| is_pr)
        .map(serde_json::from_value)
        .transpose()
        .with_context(|| format!("reading the map for {name}"))?;
    if pr_map.is_some() {
        reject_read_order(&text)?;
    }
    // A codebase or feature overview names its commit in the header: "sha <40 hex>".
    let cited_at = head
        .or_else(|| header_sha(&text).filter(|s| is_sha(s)))
        .map(str::to_owned);
    let cache = RefCell::new(HashMap::new());
    let file_at = |at: &str, path: &str| {
        cache
            .borrow_mut()
            .entry((at.to_owned(), path.to_owned()))
            .or_insert_with(|| git.show(at, path).map(Rc::<str>::from))
            .clone()
    };
    let mut citations = Vec::new();
    let mut page_errs = check_page(
        &text,
        node_ids.as_ref(),
        cited_at.as_deref(),
        base.as_deref(),
        &file_at,
        &mut |at, span| citations.push((at.to_owned(), span.to_owned())),
    );
    page_errs.extend(check_sentence(
        &text,
        if is_pr {
            limits::PR_SENTENCE_WORDS
        } else {
            limits::SENTENCE_WORDS
        },
        &|word| {
            node_ids.as_ref().is_some_and(|ids| ids.contains(word))
                || cited_at
                    .as_deref()
                    .is_some_and(|at| file_at(at, word).is_some())
        },
    ));
    let sections = if let Some((map, at)) = pr_map.as_ref().zip(head) {
        let changes = facts::changes_in(git, rules, &map.base, at, map.path.as_deref())?;
        let text_at = |path: &str| file_at(at, path);
        Some(read_order(map, &changes, &text_at, &mut |file, line| {
            let span = format!("{file}:{line}");
            match citation_problem(&span, at, &file_at) {
                Some(problem) => page_errs.push(format!("map citation {problem}")),
                None => citations.push((at.to_owned(), span.clone())),
            }
            if span.contains('`') {
                let longest = span.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(longest + 1);
                format!("{fence} {span} {fence}")
            } else {
                format!("`{span}`")
            }
        }))
    } else {
        None
    };
    // The commit that references on a side point at.
    let commit = |side: FlowSide| match side {
        FlowSide::Before => base.as_deref(),
        FlowSide::After | FlowSide::Neither => cited_at.as_deref(),
    };
    let mut images = serde_json::Map::new();
    let mut flow_errs = Vec::new();
    let mut flows_above: Vec<(FlowSide, Value)> = Vec::new();
    let mut walk_line = None;
    let mut has_picture = false;
    let has_sentence = !opening_sentence(&text).trim().is_empty();
    let mut errs = walk_blocks(&text, &mut |side, block| {
        let mut cite = |side: FlowSide, span: &str| {
            if path_lines(span).is_none() {
                return Some(format!("`{span}` is not a `path:line`"));
            }
            let Some(at) = commit(side) else {
                return (side == FlowSide::Before)
                    .then(|| format!("`{span}`: no base commit to read it at"));
            };
            let problem =
                citation_problem(span, at, &file_at).or_else(|| nameless_line(span, at, &file_at));
            if problem.is_none() {
                citations.push((at.to_owned(), span.to_owned()));
            }
            problem
        };
        match block {
            Block::Flow(spec) => {
                if let Some(node_ids) = &node_ids {
                    let boxes = spec["nodes"].as_object().into_iter().flat_map(|n| n.iter());
                    for (key, node) in boxes {
                        let Some(id) = node["n"].as_str() else {
                            continue;
                        };
                        if !node_ids.contains(id) {
                            flow_errs.push(format!("flow box {id} is not a node in the map"));
                        } else if side == FlowSide::After
                            && let Some(map) = &pr_map
                            && let Some(stop) = map.nodes.iter().find(|stop| stop.id == id)
                            && !stop.sites.is_empty()
                            && !node["kind"].as_str().is_some_and(|kind| {
                                kind.split_whitespace().any(|kind| kind == "removed")
                            })
                            && !node["paths"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_str)
                                .any(|path| stop.sites.iter().any(|site| overlaps_site(path, site)))
                        {
                            flow_errs.push(format!(
                                "After flow box {key} ({id}) has no path overlapping a site of {id}"
                            ));
                        }
                    }
                }
                if let Some(at) = commit(side) {
                    let boxes = spec["nodes"]
                        .as_object()
                        .into_iter()
                        .flat_map(|nodes| nodes.values())
                        .flat_map(|n| n["paths"].as_array().into_iter().flatten());
                    // The references behind an arrow, which its boxes list under their files.
                    let arrows = spec["edges"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(|e| e.get(4).and_then(Value::as_array).into_iter().flatten());
                    // A box lists its node's sites, which may sit on a blank or brace line; an arrow's
                    // references name code.
                    let spans = boxes
                        .map(|s| (s, false))
                        .chain(arrows.map(|s| (s, true)))
                        .filter_map(|(s, names)| Some((s.as_str()?, names)));
                    for (span, names) in spans {
                        if path_lines(span).is_some() {
                            let problem = citation_problem(span, at, &file_at).or_else(|| {
                                names.then(|| nameless_line(span, at, &file_at)).flatten()
                            });
                            match problem {
                                Some(problem) => flow_errs.push(format!("flow box {problem}")),
                                None => citations.push((at.to_owned(), span.to_owned())),
                            }
                        } else if !span.ends_with('/') {
                            match file_at(at, span) {
                                Some(text) if text.is_empty() => {}
                                // A box's file without lines previews from its top; a short file is embedded whole.
                                Some(_) => citations.push((at.to_owned(), format!("{span}:1"))),
                                None => flow_errs.push(format!(
                                    "flow box `{span}`: no such file at {}",
                                    short(at)
                                )),
                            }
                        }
                    }
                }
                flows_above.push((side, spec.clone()));
            }
            Block::Picture { line, text: scenes } => {
                let above = text.lines().take(line - 1).filter(|l| is_heading(l)).last();
                if has_picture || !above.is_some_and(is_sentence_heading) {
                    flow_errs.push(format!(
                        "picture block at line {line}: a page has one, under `## In one sentence`"
                    ));
                }
                has_picture = true;
                flow_errs.extend(picture::check(scenes, line));
            }
            Block::Example { line, text } => {
                let mut embed = |side: FlowSide, path: &str| {
                    let problem = embed_image(git, commit(side), path, &mut images).err()?;
                    // A PR often adds the picture of how things looked before it.
                    let added = side == FlowSide::Before
                        && embed_image(git, commit(FlowSide::After), path, &mut images).is_ok();
                    (!added).then_some(problem)
                };
                if !has_sentence {
                    flow_errs.push(format!(
                        "example block at line {line}: the page has no text under `## In one sentence`"
                    ));
                }
                if !has_picture {
                    flow_errs.push(format!(
                        "example block at line {line}: the page has no `picture` block above it"
                    ));
                }
                flow_errs.extend(example::check(text, line, &mut cite, &mut embed));
            }
            Block::Explorer { line, text } => {
                match walk_line {
                    Some(first) => flow_errs.push(format!(
                        "explorer block at line {line}: a page has one walk, and it is at line {first}"
                    )),
                    None => walk_line = Some(line),
                }
                flow_errs.extend(explorer::check(
                    text,
                    line,
                    &flows_above,
                    node_ids.as_ref(),
                    &mut cite,
                ));
            }
        }
    });
    errs.extend(flow_errs);
    errs.extend(page_errs);
    if !errs.is_empty() {
        bail!("{}:\n  {}", md.display(), errs.join("\n  "));
    }
    let mut ranges = HashMap::new();
    for (at, span) in citations {
        let Some((path, from, to)) =
            path_lines(&span).filter(|&(_, from, to)| from > 0 && from <= to)
        else {
            continue;
        };
        ranges
            .entry((at, path.to_owned()))
            .or_insert_with(Vec::new)
            .push((from, to));
    }
    let cache = cache.into_inner();
    let mut snippets = serde_json::json!({});
    let mut highlights = crate::highlight::Highlights::new();
    for ((at, path), ranges) in ranges {
        if let Some(Some(text)) = cache.get(&(at.clone(), path.clone())) {
            let hl = highlights.lines(&path, text);
            snippets[format!("{at}:{path}")] = preview_windows(text, &ranges, hl.as_deref());
        }
    }
    let snippets = budget_previews(snippets, PREVIEW_BUDGET);
    let diffs = match pr_map.as_ref().zip(head) {
        Some((map, head)) => node_diffs(git, map, head, &mut highlights)?,
        None => serde_json::json!({}),
    };
    let title = text
        .lines()
        .find_map(|l| l.strip_prefix("# "))
        .map_or_else(|| name.to_owned(), str::to_owned);
    let forge = git
        .run(&["remote", "get-url", "origin"])
        .ok()
        .and_then(|r| forge_url(r.trim()));
    let changed = match (base.as_deref(), head) {
        (Some(base), Some(head)) => changed_files(git, base, head),
        _ => Value::Null,
    };
    let out = out.unwrap_or_else(|| md.with_extension("html"));
    let text = match sections {
        Some(sections) => format!("{}\n\n{sections}", text.trim_end()),
        None => text,
    };
    let page = render(
        &title,
        &text,
        forge.as_deref(),
        head.filter(|_| !unpushed),
        base.as_deref(),
        cited_at.as_deref(),
        &changed,
        &snippets,
        &diffs,
        &Value::Object(images),
        &themes,
    );
    std::fs::write(&out, page).with_context(|| format!("writing {}", out.display()))?;
    Ok(out)
}

const READ_ORDER: &str = "Read order";

/// `## Read order` comes from the map, so the markdown must not hold one.
fn reject_read_order(text: &str) -> Result<()> {
    let mut fences = Fences::default();
    for line in text.lines() {
        let heading = line.trim_start_matches(' ');
        if !fences.fenced(line)
            && line.len() - heading.len() < 4
            && let Some(title) = heading
                .strip_prefix("## ")
                .or_else(|| heading.strip_prefix("##\t"))
        {
            let title = title.trim_end();
            let stem = title.trim_end_matches('#');
            let title = if stem.ends_with([' ', '\t']) {
                stem
            } else {
                title
            }
            .trim();
            if title.eq_ignore_ascii_case(READ_ORDER) {
                bail!("## {READ_ORDER} is written by the CLI from the map; remove it");
            }
        }
    }
    Ok(())
}

/// `## Read order`: the map's tour with each stop's line to open and caption, then the stops to
/// skim and the changed files no stop covers.
fn read_order(
    map: &ChangeMap,
    changes: &Changes,
    text_at: &dyn Fn(&str) -> Option<Rc<str>>,
    cite: &mut dyn FnMut(&str, u32) -> String,
) -> String {
    let files: HashSet<&str> = map
        .nodes
        .iter()
        .flat_map(|node| node.sites.iter().map(|site| site.file.as_str()))
        .collect();
    let sources = files
        .into_iter()
        .filter_map(|file| Some((file, Source::parse(file, &text_at(file)?))))
        .collect();
    let mut md = format!("## {READ_ORDER}\n\n");
    for (i, node) in map
        .tour
        .iter()
        .filter_map(|id| map.nodes.iter().find(|node| node.id == *id))
        .enumerate()
    {
        let site = stop_line(node, &sources)
            .map_or_else(String::new, |(file, line)| format!(" {}", cite(file, line)));
        let _ = writeln!(
            md,
            "{}. {}{site}: {}",
            i + 1,
            node.id,
            map_prose(&node.caption)
        );
    }
    let skim = map
        .nodes
        .iter()
        .filter(|node| node.risk == Risk::Skim)
        .map(|node| node.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(
        md,
        "\nSkim: {}.",
        if skim.is_empty() { "None" } else { &skim }
    );
    for line in changes.omitted() {
        let _ = writeln!(md, "\nNot in the map: {}", map_prose(&line));
    }
    md
}

fn map_prose(text: &str) -> String {
    let text = escape(&text.replace(['\n', '\r'], " "));
    let mut plain = String::new();
    for ch in text.chars() {
        if matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '~' | '|') {
            plain.push('\\');
        }
        plain.push(ch);
    }
    plain
}

fn overlaps_site(path: &str, site: &Site) -> bool {
    if path.ends_with('/') {
        return site.file.starts_with(path);
    }
    path_lines(path).is_some_and(|(file, start, end)| {
        file == site.file && start <= site.end as usize && end >= site.start as usize
    })
}

/// The files `base...head` changes, as `[status, path]`, or `[status, new, old]` for a rename or
/// copy. Null when git fails: the folder tree then shows only each box's own files.
fn changed_files(git: &Git, base: &str, head: &str) -> Value {
    let range = format!("{base}...{head}");
    let Ok(out) = git.run(&[
        "diff",
        "--name-status",
        "-z",
        "--find-renames",
        "--end-of-options",
        &range,
    ]) else {
        return Value::Null;
    };
    let mut fields = out.split('\0').filter(|f| !f.is_empty());
    let mut changed = Vec::new();
    while let Some(status) = fields.next() {
        let letter = &status[..1];
        let Some(path) = fields.next() else { break };
        if matches!(letter, "R" | "C") {
            let Some(new) = fields.next() else { break };
            changed.push(serde_json::json!([letter, new, path]));
        } else {
            changed.push(serde_json::json!([letter, path]));
        }
    }
    Value::Array(changed)
}

/// Each stop's share of `git diff -U3 base...head`, keyed by node id, for its chips: per file, the
/// hunks that touch its sites, every hunk of a file it deletes, and the files it moves. A file whose
/// hunks would pass `DIFF_BUDGET` keeps `hunks: null`.
fn node_diffs(
    git: &Git,
    map: &ChangeMap,
    head: &str,
    highlights: &mut crate::highlight::Highlights,
) -> Result<Value> {
    let files = facts::file_diffs(git, &map.base, head, map.path.as_deref(), 3)?;
    let merge_base = git.merge_base(&map.base, head)?;
    let mut spans: HashMap<(String, String), Option<Rc<[Value]>>> = HashMap::new();
    let mut spans_at = |rev: &str, path: &str| {
        spans
            .entry((rev.to_owned(), path.to_owned()))
            .or_insert_with(|| {
                let text = git.show(rev, path)?;
                highlights.lines(path, &text).map(Rc::from)
            })
            .clone()
    };
    let mut used = 0;
    let mut out = serde_json::Map::new();
    for node in &map.nodes {
        let mut shown: Vec<(&facts::FileDiff, Vec<&facts::Hunk>)> = Vec::new();
        for site in &node.sites {
            if shown.iter().any(|(file, _)| file.path == site.file) {
                continue;
            }
            let Some(file) = files.iter().find(|f| !f.deleted && f.path == site.file) else {
                continue;
            };
            let hunks = file
                .hunks
                .iter()
                .filter(|hunk| {
                    node.sites
                        .iter()
                        .any(|site| site.file == file.path && touches(hunk, site))
                })
                .collect();
            shown.push((file, hunks));
        }
        // Code moved out of a test path is both a rename and a site: list it once.
        let whole = node
            .deletions
            .iter()
            .filter_map(|d| files.iter().find(|f| f.deleted && f.path == d.file))
            .chain(
                node.renames
                    .iter()
                    .filter_map(|r| files.iter().find(|f| f.renamed && f.path == r.to)),
            );
        for file in whole {
            if !shown.iter().any(|(shown, _)| shown.path == file.path) {
                shown.push((file, file.hunks.iter().collect()));
            }
        }
        let mut entries = Vec::new();
        for (file, hunks) in shown {
            let base = spans_at(&merge_base, &file.old_path);
            let head = spans_at(head, &file.path);
            let hunks: Vec<Value> = hunks
                .into_iter()
                .map(|hunk| hunk_json(hunk, base.as_deref(), head.as_deref()))
                .collect();
            let mut entry = serde_json::json!({ "path": file.path, "hunks": hunks });
            if file.renamed {
                entry["from"] = file.old_path.clone().into();
            }
            let size = script_json(entry.to_string()).len();
            if used + size > DIFF_BUDGET {
                entry["hunks"] = Value::Null;
            } else {
                used += size;
            }
            entries.push(entry);
        }
        out.insert(
            node.id.clone(),
            serde_json::json!({ "symbol": node.symbol, "caption": node.caption, "files": entries }),
        );
    }
    Ok(Value::Object(out))
}

/// Whether `hunk`'s head lines, context included, reach `site`.
fn touches(hunk: &facts::Hunk, site: &Site) -> bool {
    let end = hunk.new_start + hunk.new_count.saturating_sub(1);
    hunk.new_start <= site.end && end >= site.start
}

/// A hunk as `{ old, new, lines, hl? }`: its first base and head line numbers, its lines with their
/// `+`, `-` or ` ` prefix, and each line's syntax spans from the side it comes from.
fn hunk_json(hunk: &facts::Hunk, base: Option<&[Value]>, head: Option<&[Value]>) -> Value {
    let (mut old, mut new) = (hunk.old_start as usize, hunk.new_start as usize);
    let mut lines = Vec::new();
    let mut hl = Vec::new();
    for line in &hunk.lines {
        let (side, at) = match line.as_bytes().first() {
            Some(b'+') => {
                new += 1;
                (head, new - 1)
            }
            Some(b'-') => {
                old += 1;
                (base, old - 1)
            }
            // "\ No newline at end of file"
            Some(b'\\') => continue,
            _ => {
                old += 1;
                new += 1;
                (head, new - 1)
            }
        };
        lines.push(line.as_str());
        let spans = side.and_then(|spans| spans.get(at.checked_sub(1)?));
        hl.push(spans.cloned().unwrap_or_else(|| Value::Array(Vec::new())));
    }
    let mut out =
        serde_json::json!({ "old": hunk.old_start, "new": hunk.new_start, "lines": lines });
    if base.is_some() || head.is_some() {
        out["hl"] = hl.into();
    }
    out
}

// Keep citations before context, merging adjacent windows so each source line appears once.
// `hl` holds each line's syntax spans (see `crate::highlight`); a window carries its own lines'.
fn preview_windows(text: &str, ranges: &[(usize, usize)], hl: Option<&[Value]>) -> Value {
    const CAP: usize = 5000;
    let lines: Vec<_> = text.lines().collect();
    let mut windows = vec![(1, lines.len())];
    if lines.len() > CAP {
        for context in (0..=100).rev() {
            let mut expanded: Vec<_> = ranges
                .iter()
                .map(|&(from, to)| {
                    (
                        from.saturating_sub(context).max(1),
                        to.saturating_add(context).min(lines.len()),
                    )
                })
                .collect();
            expanded.sort_unstable();
            windows.clear();
            for (from, to) in expanded {
                if let Some((_, end)) = windows.last_mut()
                    && from <= *end + 1
                {
                    *end = (*end).max(to);
                } else {
                    windows.push((from, to));
                }
            }
            if windows
                .iter()
                .map(|(from, to)| to - from + 1)
                .sum::<usize>()
                <= CAP
            {
                break;
            }
        }
    }
    let mut remaining = CAP;
    Value::Array(windows.into_iter().filter_map(|(start, end)| {
        let count = (end - start + 1).min(remaining);
        remaining -= count;
        // `whole` tells the page a window is the entire file, so it may diff whole files.
        (count > 0).then(|| {
            let mut window = serde_json::json!({"start": start, "lines": &lines[start - 1..start - 1 + count], "whole": count == lines.len()});
            if let Some(hl) = hl.and_then(|hl| hl.get(start - 1..start - 1 + count)) {
                window["hl"] = hl.into();
            }
            window
        })
    }).collect())
}

fn script_json(s: String) -> String {
    s.replace('<', "\\u003c")
}

// Count the actual escaped JSON bytes, including keys, separators and outer braces.
fn budget_previews(snippets: Value, budget: usize) -> Value {
    let Value::Object(snippets) = snippets else {
        panic!("preview map");
    };
    let mut entries: Vec<_> = snippets.into_iter().collect();
    entries.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    let mut kept = serde_json::Map::new();
    let mut used = 2;
    for (key, value) in entries {
        let bytes = script_json(
            serde_json::to_string(&key).expect("preview key") + ":" + &value.to_string(),
        )
        .len()
            + usize::from(!kept.is_empty());
        if used + bytes <= budget {
            used += bytes;
            kept.insert(key, value);
        }
    }
    Value::Object(kept)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `</script` or `<!--` in the markdown would end or break the data block; the page undoes this.
fn guard(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut rest = md;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let script = tail
            .get(1..8)
            .is_some_and(|t| t.eq_ignore_ascii_case("/script"));
        out.push_str(if script || tail.starts_with("<!--") {
            "<\\"
        } else {
            "<"
        });
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

/// Joins the palette stylesheets given with `--theme`. A file that could close the page's
/// `<style>` is refused, so a theme cannot add markup or scripts.
fn read_themes(paths: &[PathBuf]) -> Result<String> {
    let mut css = String::new();
    for path in paths {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading theme {}", path.display()))?;
        if text.to_ascii_lowercase().contains("</style") {
            bail!("theme {} contains `</style`", path.display());
        }
        css.push_str(&text);
        css.push('\n');
    }
    Ok(css)
}

/// The page for `md`. `sha` is the commit the `path:line` references point at (or `None` to read
/// "sha <40 hex>" from the header line); `base` is the commit for references under Before.
/// `head` remains available for embedded `snippets` even when forge links are disabled.
/// `changed` is the files the change touches (see `changed_files`), or null.
/// `diffs` is each stop's diff for its chips (see `node_diffs`).
/// `images` is the example cards' pictures (see `embed_image`).
/// `themes` is extra palette CSS, added after the page stylesheet (see `read_themes`).
#[allow(clippy::too_many_arguments)]
pub fn render(
    title: &str,
    md: &str,
    forge: Option<&str>,
    sha: Option<&str>,
    base: Option<&str>,
    head: Option<&str>,
    changed: &Value,
    snippets: &Value,
    diffs: &Value,
    images: &Value,
    themes: &str,
) -> String {
    let config = serde_json::json!({ "forge": forge, "sha": sha, "base": base, "head": head, "changed": changed })
        .to_string();
    let values = [
        ("TITLE", escape(title)),
        ("STYLE", format!("{STYLE}{themes}")),
        ("SCRIPT", SCRIPT.to_string()),
        ("MD", guard(md)),
        ("CONFIG", script_json(config)),
        ("CODE", script_json(snippets.to_string())),
        ("DIFFS", script_json(diffs.to_string())),
        ("IMAGES", script_json(images.to_string())),
    ];
    // One pass over the template, so placeholder-like text inside the values is left alone.
    let mut out = String::with_capacity(TEMPLATE.len() + STYLE.len() + SCRIPT.len() + md.len());
    let mut rest = TEMPLATE;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        match tail.find("}}").and_then(|j| {
            values
                .iter()
                .find(|(k, _)| *k == &tail[..j])
                .map(|v| (j, v))
        }) {
            Some((j, (_, v))) => {
                out.push_str(v);
                rest = &tail[j + 2..];
            }
            None => {
                out.push_str("{{");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `path:line` or `path:start-end` in a code span: the path and the first and last lines cited.
fn cited(span: &str) -> Option<(&str, usize, usize)> {
    path_lines(span).filter(|(path, _, _)| {
        !path.contains(char::is_whitespace)
            && (path.contains('/') || path.contains('.'))
            && !path.contains("://")
    })
}

fn path_lines(span: &str) -> Option<(&str, usize, usize)> {
    let (path, lines) = span.rsplit_once(':')?;
    let ok_lines = lines
        .split('-')
        .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if path.is_empty() || !ok_lines {
        return None;
    }
    let from = lines.split('-').next()?.parse().ok()?;
    Some((path, from, lines.rsplit('-').next()?.parse().ok()?))
}

/// The code spans of a line as CommonMark finds them, and the line with them blanked out.
fn spans(line: &str) -> (Vec<&str>, String) {
    let run = |s: &str| s.bytes().take_while(|&b| b == b'`').count();
    let mut found = Vec::new();
    let mut prose = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find('`') {
        prose.push_str(&rest[..i]);
        let open = run(&rest[i..]);
        let after = &rest[i + open..];
        let mut close = None;
        let mut j = 0;
        while let Some(k) = after[j..].find('`') {
            let len = run(&after[j + k..]);
            if len == open {
                close = Some(j + k);
                break;
            }
            j += k + len;
        }
        let Some(c) = close else {
            prose.push_str(&rest[i..i + open]);
            rest = after;
            continue;
        };
        let code = &after[..c];
        found.push(
            match code.strip_prefix(' ').and_then(|t| t.strip_suffix(' ')) {
                Some(inner) if !inner.trim().is_empty() => inner,
                _ => code,
            },
        );
        prose.push(' ');
        rest = &after[c + open..];
    }
    prose.push_str(rest);
    (found, prose)
}

fn short(sha: &str) -> &str {
    &sha[..10.min(sha.len())]
}

fn citation_problem(
    span: &str,
    sha: &str,
    file_at: &dyn Fn(&str, &str) -> Option<Rc<str>>,
) -> Option<String> {
    let (path, from, last) = path_lines(span)?;
    let short = short(sha);
    let Some(text) = file_at(sha, path) else {
        return Some(format!("`{span}`: no such file at {short}"));
    };
    let lines: Vec<&str> = text.lines().collect();
    let n = lines.len();
    if from > last {
        return Some(format!("`{span}`: the range is reversed"));
    }
    if last > n || from == 0 {
        return Some(format!("`{span}`: the file has {n} lines at {short}"));
    }
    None
}

/// A single-line reference cites a name, so a blank line or a lone `])` is off by one.
/// Call it on a span that [`citation_problem`] accepts.
fn nameless_line(
    span: &str,
    sha: &str,
    file_at: &dyn Fn(&str, &str) -> Option<Rc<str>>,
) -> Option<String> {
    let (path, from, last) = path_lines(span)?;
    let text = file_at(sha, path)?;
    let lines: Vec<&str> = text.lines().collect();
    let named = |i: usize| has_name(lines[i - 1]);
    if from != last || named(from) {
        return None;
    }
    let n = lines.len();
    let nearest = (1..n)
        .flat_map(|d| [Some(from + d), from.checked_sub(d)])
        .flatten()
        .find(|&i| (1..=n).contains(&i) && named(i));
    let problem = format!(
        "`{span}`: line {from} is blank or only punctuation at {}",
        short(sha)
    );
    Some(match nearest {
        Some(i) => format!("{problem}; did you mean `{path}:{i}`?"),
        None => problem,
    })
}

/// Code fences as CommonMark opens and closes them.
#[derive(Default)]
struct Fences(Option<(u8, usize)>);

impl Fences {
    fn fenced(&mut self, line: &str) -> bool {
        let t = line.trim_start();
        let c = t.bytes().next().filter(|&b| b == b'`' || b == b'~');
        let n = c.map_or(0, |c| t.bytes().take_while(|&b| b == c).count());
        match (self.0, c) {
            (None, Some(c)) if n >= 3 => {
                self.0 = Some((c, n));
                true
            }
            (None, _) => false,
            (Some((open, len)), Some(c)) if c == open && n >= len && t[n..].trim().is_empty() => {
                self.0 = None;
                true
            }
            (Some(_), _) => true,
        }
    }
}

/// What a reader would trip over on the page: `path:line` references that
/// point at no line or at a single line that is blank or only punctuation (at `base` under
/// "### Before", else at `head`), node ids the map does not
/// have. `file_at(sha, path)` gives a file's text, or `None` when the file is not there.
/// Calls `on_cited(sha, span)` for each reference that resolves to a line.
pub fn check_page(
    md: &str,
    node_ids: Option<&HashSet<String>>,
    head: Option<&str>,
    base: Option<&str>,
    file_at: &dyn Fn(&str, &str) -> Option<Rc<str>>,
    on_cited: &mut dyn FnMut(&str, &str),
) -> Vec<String> {
    let mut errs = Vec::new();
    let (mut fences, mut in_before) = (Fences::default(), false);
    for (i, line) in md.lines().enumerate() {
        let at = format!("line {}", i + 1);
        if fences.fenced(line) {
            continue;
        }
        if line.starts_with("## ") {
            in_before = false;
        } else if let Some(h) = line.strip_prefix("### ") {
            in_before = h.trim_start().to_lowercase().starts_with("before");
        }
        let (code, prose) = spans(line);
        let sha = if in_before { base } else { head };
        if let Some(sha) = sha {
            for span in code.iter().filter(|s| cited(s).is_some()) {
                match citation_problem(span, sha, file_at)
                    .or_else(|| nameless_line(span, sha, file_at))
                {
                    Some(problem) => errs.push(format!("{at}: {problem}")),
                    None => on_cited(sha, span),
                }
            }
        }
        if let Some(node_ids) = node_ids {
            for word in prose.split(|c: char| !c.is_ascii_alphanumeric()) {
                if is_numbered(word, "N") && !node_ids.contains(word) {
                    errs.push(format!("{at}: {word} is not a node in the map"));
                }
            }
        }
    }
    errs
}

/// Problems in `## In one sentence`: over `max` words, or a word only someone who knows the code
/// can read: code, a call, a `path:line`, or a word `in_repo` knows as a file or node id.
fn check_sentence(md: &str, max: usize, in_repo: &dyn Fn(&str) -> bool) -> Vec<String> {
    let text = opening_sentence(md);
    let what = "\"In one sentence\"";
    let mut errs: Vec<String> = wordy(what, &text, max).into_iter().collect();
    if text.contains('`') {
        errs.push(format!("{what} has code: say it in everyday words"));
    }
    for word in text.split_whitespace() {
        let is_call = word.contains("()");
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        // A time or a ratio such as 10.30:45 has the shape of a citation too.
        let is_citation = cited(word).is_some_and(|(path, ..)| path.contains(char::is_alphabetic));
        if is_call || word.contains("::") || is_citation || in_repo(word) {
            errs.push(format!("{what} names {word}: say it in everyday words"));
        }
    }
    errs
}

/// The text under `## In one sentence`, empty when the page has none.
fn opening_sentence(md: &str) -> String {
    let mut fences = Fences::default();
    md.lines()
        .filter(|line| !fences.fenced(line))
        .skip_while(|line| !is_sentence_heading(line))
        .skip(1)
        .take_while(|line| !is_heading(line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_heading(line: &str) -> bool {
    line.trim_start_matches('#').starts_with(' ') && line.starts_with('#')
}

fn is_sentence_heading(line: &str) -> bool {
    line.strip_prefix("## ")
        .is_some_and(|title| title.trim().eq_ignore_ascii_case("In one sentence"))
}

/// Adds the picture at `path` to `images` as a data URL under `<commit>:<path>`, so the page works
/// without the repo. The error is the problem to show.
fn embed_image(
    git: &Git,
    at: Option<&str>,
    path: &str,
    images: &mut serde_json::Map<String, Value>,
) -> Result<(), String> {
    let Some(at) = at else {
        return Err(format!("`{path}`: no commit to read it at"));
    };
    let extension = path.rsplit('.').next().unwrap_or_default();
    let Some((_, mime, start)) = IMAGE_TYPES
        .iter()
        .find(|(known, ..)| extension.eq_ignore_ascii_case(known))
    else {
        return Err(format!("`{path}` is not a picture the page can show"));
    };
    let key = format!("{at}:{path}");
    let bytes = git
        .run_bytes(&["cat-file", "blob", &key])
        .map_err(|_| format!("`{path}`: no such file at {}", short(at)))?;
    // Text can open with a byte order mark and blank lines; no other type starts with either.
    let content = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    if !content.trim_ascii_start().starts_with(start) {
        return Err(format!(
            "`{path}` holds no {extension} picture (a file kept in Git LFS is only a pointer)"
        ));
    }
    let url = format!("data:{mime};base64,{}", BASE64_STANDARD.encode(bytes));
    images.insert(key, Value::String(url));
    let used: usize = images
        .values()
        .filter_map(Value::as_str)
        .map(str::len)
        .sum();
    if used > IMAGE_BUDGET {
        return Err(format!(
            "`{path}`: the pictures take {} KiB on the page, the limit is {}",
            used / 1024,
            IMAGE_BUDGET / 1024
        ));
    }
    Ok(())
}

/// Problems in the ```` ```flow ```` blocks of `md` (empty when all are valid).
#[cfg(test)]
pub fn check_flows(md: &str) -> Vec<String> {
    walk_blocks(md, &mut |_, _| {})
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlowSide {
    Before,
    After,
    Neither,
}

/// A fenced block the page draws: a flow diagram, or a picture, example or explorer with the line
/// it starts on.
enum Block<'a> {
    Flow(&'a Value),
    Picture { line: usize, text: &'a str },
    Example { line: usize, text: &'a str },
    Explorer { line: usize, text: &'a str },
}

/// Calls `on_block` with each valid flow block and each other block, in page order.
fn walk_blocks(md: &str, on_block: &mut dyn FnMut(FlowSide, Block)) -> Vec<String> {
    let (mut side, mut fences) = (FlowSide::Neither, Fences::default());
    let mut errs = Vec::new();
    // The open block: its language, first line and lines so far.
    let mut block: Option<(&str, usize, Vec<&str>)> = None;
    for (i, line) in md.lines().enumerate() {
        let was_open = fences.0.is_some();
        let fenced = fences.fenced(line);
        if let Some((lang, start, lines)) = &mut block {
            if fences.0.is_some() {
                lines.push(line);
                continue;
            }
            let text = lines.join("\n");
            let (line, text) = (*start, text.as_str());
            match *lang {
                "picture" => on_block(side, Block::Picture { line, text }),
                "example" => on_block(side, Block::Example { line, text }),
                "explorer" => on_block(side, Block::Explorer { line, text }),
                _ => {
                    if let Some(spec) = check_flow(text, line, &mut errs) {
                        on_block(side, Block::Flow(&spec));
                    }
                }
            }
            block = None;
        } else if fenced && !was_open {
            // The page takes a block's language from the first word of its info string.
            let info = line.trim_start().trim_start_matches(['`', '~']);
            if let Some(lang @ ("flow" | "picture" | "example" | "explorer")) =
                info.split_whitespace().next()
            {
                block = Some((lang, i + 1, Vec::new()));
            }
        } else if !fenced {
            if line.starts_with("# ") || line.starts_with("## ") {
                side = FlowSide::Neither;
            } else if let Some(h) = line.strip_prefix("### ") {
                let word = h
                    .trim_start()
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or_default();
                side = if word.eq_ignore_ascii_case("before") {
                    FlowSide::Before
                } else if word.eq_ignore_ascii_case("after") {
                    FlowSide::After
                } else {
                    FlowSide::Neither
                };
            }
        }
    }
    if let Some((lang, start, _)) = block {
        errs.push(format!("{lang} block at line {start}: not closed"));
    }
    errs
}

fn check_flow(text: &str, line: usize, errs: &mut Vec<String>) -> Option<Value> {
    let mut err = |msg: String| errs.push(format!("flow block at line {line}: {msg}"));
    let spec: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            err(format!("not valid JSON ({e})"));
            return None;
        }
    };
    let (Some(nodes), Some(tiers)) = (
        spec.get("nodes").and_then(Value::as_object),
        spec.get("tiers").and_then(Value::as_array),
    ) else {
        err("needs \"nodes\" (object) and \"tiers\" (array)".into());
        return None;
    };
    let edges = spec.get("edges").and_then(Value::as_array);
    let edges = edges.map(Vec::as_slice).unwrap_or_default();
    [
        over("the diagram", nodes.len(), limits::BOXES, "boxes"),
        over("the diagram", edges.len(), limits::ARROWS, "arrows"),
    ]
    .into_iter()
    .flatten()
    .for_each(&mut err);
    for (id, n) in nodes {
        match n.get("label").and_then(Value::as_str) {
            Some(label) => {
                let what = format!("node {id}: \"label\"");
                wordy(&what, label, limits::LABEL_WORDS)
                    .into_iter()
                    .for_each(&mut err);
            }
            None => err(format!("node {id} needs a \"label\"")),
        }
        if n.get("sym").is_some_and(|sym| !sym.is_string()) {
            err(format!("node {id}: \"sym\" must be a string"));
        }
        for k in n
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .split_whitespace()
        {
            if !NODE_KINDS.contains(&k) {
                err(format!("node {id}: unknown kind \"{k}\""));
            }
        }
        if let Some(paths) = n.get("paths") {
            let ok = paths
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_string));
            if !ok {
                err(format!("node {id}: \"paths\" must be a list of strings"));
            }
        }
    }
    let mut placed: Vec<&str> = Vec::new();
    for tier in tiers {
        for lane in tier.as_array().map(Vec::as_slice).unwrap_or_default() {
            let (Some(name), Some(ids)) = (
                lane.get("name").and_then(Value::as_str),
                lane.get("ids").and_then(Value::as_array),
            ) else {
                err("each tier is a list of lanes {\"name\", \"ids\"}".into());
                continue;
            };
            for id in ids.iter().filter_map(Value::as_str) {
                if !nodes.contains_key(id) {
                    err(format!("lane {name}: no node {id}"));
                } else if placed.contains(&id) {
                    err(format!("node {id} is in more than one lane"));
                }
                placed.push(id);
            }
            if let Some(groups) = lane.get("groups") {
                let Some(groups) = groups.as_array() else {
                    err(format!("lane {name}: \"groups\" must be a list"));
                    continue;
                };
                let mut grouped = HashSet::new();
                for group in groups {
                    let (Some(group_name), Some(group_ids)) = (
                        group.get("name").and_then(Value::as_str),
                        group.get("ids").and_then(Value::as_array),
                    ) else {
                        err(format!(
                            "lane {name}: each group needs \"name\" (string) and \"ids\" (list of strings)"
                        ));
                        continue;
                    };
                    for id in group_ids {
                        let Some(id) = id.as_str() else {
                            err(format!(
                                "lane {name}, group {group_name}: \"ids\" must be a list of strings"
                            ));
                            continue;
                        };
                        if !ids.iter().any(|lane_id| lane_id.as_str() == Some(id)) {
                            err(format!(
                                "lane {name}, group {group_name}: node {id} is not in lane"
                            ));
                        } else if !grouped.insert(id) {
                            err(format!("lane {name}: node {id} is in more than one group"));
                        }
                    }
                }
            }
        }
    }
    for id in nodes.keys() {
        if !placed.contains(&id.as_str()) {
            err(format!("node {id} is in no lane"));
        }
    }
    for e in edges {
        let end = |i: usize| e.get(i).and_then(Value::as_str);
        match (end(0), end(1)) {
            (Some(a), Some(b)) if placed.contains(&a) && placed.contains(&b) => {
                let label = end(2).unwrap_or_default();
                wordy(
                    &format!("edge {a} → {b}: the label"),
                    label,
                    limits::ARROW_WORDS,
                )
                .into_iter()
                .for_each(&mut err);
                if let Some(style) = e.get(3).filter(|s| !s.is_null())
                    && !style.as_str().is_some_and(|s| EDGE_STYLES.contains(&s))
                {
                    err(format!("edge {a} → {b}: unknown style {style}"));
                }
            }
            _ => err(format!("edge {e}: both ends must be placed nodes")),
        }
    }
    Some(spec)
}

/// https web URL of a remote, from ssh or https remote URLs; `None` when it is not one.
fn forge_url(remote: &str) -> Option<String> {
    let mut u = if let Some(rest) = remote.strip_prefix("git@") {
        format!("https://{}", rest.replacen(':', "/", 1))
    } else if let Some(rest) = remote.strip_prefix("ssh://git@") {
        let (host, path) = rest.split_once('/')?;
        format!("https://{}/{path}", host.split(':').next()?)
    } else {
        let rest = remote.strip_prefix("https://")?;
        // Drop credentials: https://user:token@host/…
        let rest = match rest.split_once('/') {
            Some((auth, path)) => format!("{}/{path}", auth.rsplit('@').next()?),
            None => rest.to_owned(),
        };
        format!("https://{rest}")
    };
    if let Some(s) = u.strip_suffix(".git") {
        u = s.to_owned();
    }
    let u = u.trim_end_matches('/').to_owned();
    let path = u.strip_prefix("https://")?.split_once('/')?.1;
    (!path.is_empty()).then_some(u)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempRepo;

    fn render_page(git: &Git, md: &Path, unpushed: bool) -> Result<PathBuf> {
        let rules = Rules::load(None).expect("rules");
        run(git, &rules, md, None, unpushed, &[])
    }

    fn pr_fixture(repo: &TempRepo) -> PathBuf {
        repo.write("src/app.rs", "old\nold\n");
        let base = repo.commit("base");
        repo.write("src/app.rs", "old\nnew\n");
        repo.write(
            "app.test.js",
            "test('adds a line', () => {});\ntest('direct check', () => app());\n",
        );
        repo.write("was.gif", "GIF89a");
        let head = repo.commit("head");
        repo.write(
            &format!("{head}.json"),
            &serde_json::json!({
                "version": 1, "base": base, "head": head,
                "nodes": [{
                    "id": "N1", "symbol": "app", "lane": "code", "risk": "skim",
                    "caption": "Add the second line",
                    "sites": [{"file": "src/app.rs", "start": 2, "end": 2}]
                }],
                "edges": [], "tour": ["N1"]
            })
            .to_string(),
        );
        repo.path().join(format!("{head}.review.md"))
    }

    #[test]
    fn node_diffs_give_each_stop_its_own_hunks_and_its_deleted_and_moved_files() {
        let repo = TempRepo::new("page-node-diffs");
        let lines = |changed: &[usize]| -> String {
            (1..=20)
                .map(|n| {
                    if changed.contains(&n) {
                        format!("n{n}\n")
                    } else {
                        format!("l{n}\n")
                    }
                })
                .collect()
        };
        repo.write("a.txt", &lines(&[]));
        repo.write("gone.txt", "bye\n");
        repo.write("moved.txt", "same\n");
        repo.write("old.txt", &lines(&[]));
        let base = repo.commit("base");
        repo.write("a.txt", &lines(&[2, 18]));
        repo.git(&["rm", "-q", "gone.txt"]);
        repo.git(&["rm", "-q", "moved.txt", "old.txt"]);
        repo.write("dir/moved.txt", "same\n");
        repo.write("new.txt", &lines(&[10]));
        let head = repo.commit("head");
        let map: ChangeMap = serde_json::from_value(serde_json::json!({
            "version": 1, "base": base, "head": head, "edges": [], "tour": ["N1", "N2", "N3"],
            "nodes": [
                {"id": "N1", "symbol": "top", "lane": "code", "risk": "skim", "caption": "Top line",
                 "sites": [{"file": "a.txt", "start": 2, "end": 2}]},
                {"id": "N2", "symbol": "bottom", "lane": "code", "risk": "skim", "caption": "Bottom line",
                 "sites": [{"file": "a.txt", "start": 18, "end": 18}],
                 "deletions": [{"file": "gone.txt"}],
                 "renames": [{"from": "moved.txt", "to": "dir/moved.txt"}]},
                {"id": "N3", "symbol": "moved", "lane": "code", "risk": "skim", "caption": "Edited move",
                 "sites": [{"file": "new.txt", "start": 10, "end": 10}],
                 "renames": [{"from": "old.txt", "to": "new.txt"}]}
            ]
        }))
        .expect("map");
        let git = Git::new(repo.path());
        let mut highlights = crate::highlight::Highlights::new();

        let diffs = node_diffs(&git, &map, &head, &mut highlights).expect("diffs");

        assert_eq!(
            diffs["N1"],
            serde_json::json!({"symbol": "top", "caption": "Top line", "files": [{"path": "a.txt", "hunks": [
                {"old": 1, "new": 1, "lines": [" l1", "-l2", "+n2", " l3", " l4", " l5"]}
            ]}]})
        );
        assert_eq!(
            diffs["N2"]["files"],
            serde_json::json!([
                {"path": "a.txt", "hunks": [
                    {"old": 15, "new": 15, "lines": [" l15", " l16", " l17", "-l18", "+n18", " l19", " l20"]}
                ]},
                {"path": "gone.txt", "hunks": [{"old": 1, "new": 0, "lines": ["-bye"]}]},
                {"path": "dir/moved.txt", "from": "moved.txt", "hunks": []}
            ])
        );
        assert_eq!(
            diffs["N3"]["files"],
            serde_json::json!([{"path": "new.txt", "from": "old.txt", "hunks": [
                {"old": 7, "new": 7, "lines": [" l7", " l8", " l9", "-l10", "+n10", " l11", " l12", " l13"]}
            ]}])
        );
    }

    #[test]
    fn hunk_spans_come_from_the_side_of_each_line() {
        let hunk = facts::Hunk {
            old_start: 4,
            new_start: 4,
            new_count: 2,
            lines: vec![
                " same".into(),
                "-old".into(),
                "+new".into(),
                "\\ No newline at end of file".into(),
            ],
        };
        let spans = |tag: &str| -> Vec<Value> {
            (1..=6)
                .map(|n| serde_json::json!([0, 1, format!("{tag}{n}")]))
                .collect()
        };

        let json = hunk_json(&hunk, Some(&spans("base")), Some(&spans("head")));

        assert_eq!(json["lines"], serde_json::json!([" same", "-old", "+new"]));
        assert_eq!(
            json["hl"],
            serde_json::json!([[0, 1, "head4"], [0, 1, "base5"], [0, 1, "head5"]])
        );
        assert!(hunk_json(&hunk, None, None).get("hl").is_none());
    }

    #[test]
    fn pr_page_rejects_a_hand_written_read_order() {
        let repo = TempRepo::new("page-map-heading");
        let md = pr_fixture(&repo);
        let git = Git::new(repo.path());
        std::fs::write(&md, "# T\n\n## Read order\n1. N1\n").expect("write overview");
        let err = render_page(&git, &md, false).expect_err("hand-written heading");
        assert_eq!(
            err.to_string(),
            "## Read order is written by the CLI from the map; remove it"
        );
    }

    #[test]
    fn pr_page_ends_with_the_read_order() {
        let repo = TempRepo::new("page-map-sections");
        let md = pr_fixture(&repo);
        let source = "# T\n\n```md\n## Read order\n```\n";
        std::fs::write(&md, source).expect("write overview");
        let html = render_page(&Git::new(repo.path()), &md, false).expect("render page");
        let html = std::fs::read_to_string(html).expect("read page");
        let after_example = html
            .split_once("```md\n## Read order\n```")
            .expect("example")
            .1;
        assert!(after_example.starts_with(
            "\n\n## Read order\n\n1. N1 `src/app.rs:2`: Add the second line\n\nSkim: N1.\n\nNot in the map: 1 test file (app.test.js)\n"
        ));
        assert_eq!(std::fs::read_to_string(md).expect("read overview"), source);
    }

    #[test]
    fn read_order_cites_the_declaration_not_the_first_changed_line() {
        let repo = TempRepo::new("page-map-stop-line");
        repo.write("src/lib.rs", "fn a() {\n    1;\n}\n");
        let base = repo.commit("base");
        repo.write(
            "src/lib.rs",
            "fn a() {\n    1;\n}\n\n/// Adds b.\n#[inline]\nfn b() {\n    2;\n}\n",
        );
        let head = repo.commit("head");
        let map = serde_json::json!({
            "version": 1, "base": base, "head": head, "edges": [], "tour": ["N1"],
            "nodes": [{
                "id": "N1", "symbol": "b", "lane": "code", "risk": "read", "caption": "Add b",
                "sites": [{"file": "src/lib.rs", "start": 4, "end": 9}]
            }]
        });
        repo.write(&format!("{head}.json"), &map.to_string());
        let md = repo.path().join(format!("{head}.review.md"));
        std::fs::write(&md, "# T\n").expect("write overview");

        let html = render_page(&Git::new(repo.path()), &md, false).expect("render page");

        let html = std::fs::read_to_string(html).expect("read page");
        assert!(html.contains("\n1. N1 `src/lib.rs:7`: Add b\n"));
    }

    #[test]
    fn after_boxes_must_cite_a_node_site() {
        let repo = TempRepo::new("page-map-flow");
        let md = pr_fixture(&repo);
        let git = Git::new(repo.path());
        let flow = |path| {
            format!(
                "```flow\n{{\"nodes\":{{\"box-a\":{{\"label\":\"A\",\"n\":\"N1\",\"paths\":[\"{path}\"]}}}},\"tiers\":[[{{\"name\":\"code\",\"ids\":[\"box-a\"]}}]],\"edges\":[]}}\n```"
            )
        };
        let write = |path| {
            std::fs::write(
                &md,
                format!(
                    "# T\n\n## Flow\n### Before\n{}\n\n### After\n{}\n",
                    flow("src/app.rs:1"),
                    flow(path)
                ),
            )
            .expect("write overview");
        };
        write("src/app.rs:1");
        let err = render_page(&git, &md, false).expect_err("After box misses the site's lines");
        assert!(
            err.to_string()
                .contains("After flow box box-a (N1) has no path overlapping a site")
        );
        for path in ["src/app.rs:1-2", "src/"] {
            write(path);
            render_page(&git, &md, false).expect("After box overlaps the site");
        }
    }

    #[test]
    fn after_boxes_for_deleted_or_moved_code_need_no_site_overlap() {
        let repo = TempRepo::new("page-map-removed");
        let md = pr_fixture(&repo);
        let git = Git::new(repo.path());
        let map_file = md.with_extension("").with_extension("json");
        let mut map: Value = read_json(&map_file).expect("read map");
        let write_flow = |kind| {
            std::fs::write(
                &md,
                format!(
                    "# T\n\n## Flow\n### After\n```flow\n{{\"nodes\":{{\"box-a\":{{\"label\":\"A\",\"n\":\"N1\",\"kind\":\"{kind}\",\"paths\":[\"src/app.rs:1\"]}}}},\"tiers\":[[{{\"name\":\"code\",\"ids\":[\"box-a\"]}}]],\"edges\":[]}}\n```\n"
                ),
            )
            .expect("write overview");
        };
        write_flow("removed store");
        render_page(&git, &md, false).expect("removed box needs no overlap");

        map["nodes"][0]["sites"] = serde_json::json!([]);
        std::fs::write(map_file, map.to_string()).expect("write map");
        write_flow("existing");
        render_page(&git, &md, false).expect("node without sites needs no overlap");
    }

    #[test]
    fn forge_urls() {
        let cases = [
            ("git@github.com:o/r.git", Some("https://github.com/o/r")),
            (
                "ssh://git@gitlab.com:22/g/r.git",
                Some("https://gitlab.com/g/r"),
            ),
            (
                "https://tok@github.com/o/r/",
                Some("https://github.com/o/r"),
            ),
            ("https://github.com", None),
            ("/local/path", None),
        ];
        for (remote, want) in cases {
            assert_eq!(forge_url(remote).as_deref(), want, "{remote}");
        }
    }

    #[test]
    fn render_fills_once_and_guards_script() {
        let md = "# T\n</SCRIPT> <!-- x {{CONFIG}}";
        let page = render(
            "a<b",
            md,
            Some("https://h/o/r"),
            None,
            None,
            None,
            &Value::Null,
            &serde_json::json!({"a.rs": "</script>"}),
            &serde_json::json!({"N1": {"caption": "</script>"}}),
            &serde_json::json!({"a.png": "</script>"}),
            ":root[data-palette=\"mine\"] { --bg: red; }\n",
        );
        assert!(page.contains("<title>a&lt;b</title>"));
        assert!(page.contains(r#"{"a.rs":"\u003c/script>"}"#));
        assert!(!page.contains("{{CODE}}"));
        assert!(page.contains("{\"N1\":{\"caption\":\"\\u003c/script>\"}}"));
        assert!(!page.contains("{{DIFFS}}"));
        assert!(page.contains(r#"{"a.png":"\u003c/script>"}"#));
        assert!(page.contains("<\\/SCRIPT> <\\!-- x {{CONFIG}}"));
        assert!(page.contains(r#""forge":"https://h/o/r""#));
        assert!(!page.contains("{{MD}}") && !page.contains("{{TITLE}}"));
        assert!(!page.contains("{{STYLE}}") && page.contains("<style>\n/* Color, font"));
        assert!(page.contains(":root[data-palette=\"mine\"] { --bg: red; }\n</style>"));
        assert!(
            !page.contains("{{SCRIPT}}") && page.contains("<script type=\"module\">\n// Shared")
        );
    }

    #[test]
    fn read_themes_refuses_a_style_end_tag() {
        let repo = crate::testutil::TempRepo::new("themes");
        repo.write("ok.css", ":root[data-palette=\"ok\"] { --bg: red; }");
        repo.write("bad.css", "a {}</STYLE><script>alert(1)</script>");
        let (ok, bad) = (repo.path().join("ok.css"), repo.path().join("bad.css"));
        let css = read_themes(std::slice::from_ref(&ok)).expect("read ok theme");
        assert!(css.contains("data-palette=\"ok\""));
        let err = read_themes(&[ok, bad]).expect_err("refuse </style");
        assert!(format!("{err}").contains("bad.css"), "{err}");
    }

    #[test]
    fn changed_files_lists_status_and_rename_source() {
        let repo = crate::testutil::TempRepo::new("changed-files");
        repo.write("kept.rs", "a\n");
        repo.write("gone.rs", "b\n");
        repo.write("old.rs", "one\ntwo\nthree\nfour\n");
        let base = repo.commit("base");
        repo.write("kept.rs", "a2\n");
        repo.git(&["rm", "-q", "gone.rs"]);
        repo.git(&["rm", "-q", "old.rs"]);
        repo.write("dir/new.rs", "one\ntwo\nthree\nfour\n");
        repo.write("added.rs", "c\n");
        let head = repo.commit("head");
        assert_eq!(
            changed_files(&Git::new(repo.path()), &base, &head),
            serde_json::json!([
                ["A", "added.rs"],
                ["R", "dir/new.rs", "old.rs"],
                ["D", "gone.rs"],
                ["M", "kept.rs"]
            ])
        );
        assert_eq!(
            changed_files(&Git::new(repo.path()), "nope", &head),
            Value::Null
        );
    }

    #[test]
    fn code_previews_store_whole_files_and_cap_windows_by_commit() {
        let repo = crate::testutil::TempRepo::new("code-previews");
        repo.write("a.rs", &format!("</script>\n{}", "line\n".repeat(19)));
        let large = (1..=6000)
            .map(|n| format!("line {n}\n"))
            .collect::<String>();
        repo.write("large.rs", &large);
        repo.write("window.rs", &large);
        let base = repo.commit("code");
        repo.write("a.rs", &format!("</script>\n{}", "new\n".repeat(19)));
        let head = repo.commit("new code");
        let md = repo.path().join(format!("{head}.md"));
        let flow = r#"```flow
{"nodes":{"a":{"label":"A","paths":["a.rs:10","large.rs:5990-6000","a.rs","skills/"]}},"tiers":[[{"name":"code","ids":["a"]}]]}
```"#;
        std::fs::write(
            &md,
            format!("# T\n`a.rs:1-2` and `a.rs:19-20` and `large.rs:100-102` and `window.rs:1-2` and `window.rs:100-102`\n{flow}\n## Flow\n### Before\n`large.rs:5900`\n{flow}\n"),
        )
        .expect("write overview");
        repo.write(
            &format!("{head}.json"),
            &serde_json::json!({"base": base}).to_string(),
        );
        let out = render_page(&Git::new(repo.path()), &md, true).expect("render page");
        let page = std::fs::read_to_string(out).expect("read page");
        let json = page
            .split_once("id=\"code\">")
            .expect("code data block")
            .1
            .split_once("</script>")
            .expect("closed data block")
            .0;
        assert!(!json.contains('<'));
        let mut snippets: Value = serde_json::from_str(json).expect("snippet JSON");
        assert_eq!(snippets.as_object().expect("snippet map").len(), 5);
        // Syntax spans ride along with each window; this test is about the windows.
        assert_eq!(
            snippets[format!("{head}:a.rs")][0]["hl"][0],
            serde_json::json!([2, 6, "t"])
        );
        for windows in snippets.as_object_mut().expect("snippet map").values_mut() {
            for window in windows.as_array_mut().expect("windows") {
                window.as_object_mut().expect("window").remove("hl");
            }
        }
        assert_eq!(
            snippets[format!("{head}:a.rs")],
            serde_json::json!([{"start": 1, "lines":
                std::iter::once("</script>").chain(std::iter::repeat_n("new", 19)).collect::<Vec<_>>(), "whole": true}])
        );
        assert_eq!(
            snippets[format!("{base}:a.rs")],
            serde_json::json!([{"start": 1, "lines":
                std::iter::once("</script>").chain(std::iter::repeat_n("line", 19)).collect::<Vec<_>>(), "whole": true}])
        );
        assert_eq!(
            snippets[format!("{head}:large.rs")],
            serde_json::json!([{"start": 1, "lines":
                (1..=202).map(|n| format!("line {n}")).collect::<Vec<_>>(), "whole": false},
                {"start": 5890, "lines": (5890..=6000).map(|n| format!("line {n}")).collect::<Vec<_>>(), "whole": false}])
        );
        assert_eq!(
            snippets[format!("{base}:large.rs")],
            serde_json::json!([{"start": 5800, "lines":
                (5800..=6000).map(|n| format!("line {n}")).collect::<Vec<_>>(), "whole": false}])
        );
        assert_eq!(
            snippets[format!("{head}:window.rs")],
            serde_json::json!([{"start": 1, "lines":
                (1..=202).map(|n| format!("line {n}")).collect::<Vec<_>>(), "whole": false}])
        );
        assert_eq!(
            budget_previews(serde_json::json!({"c": 0, "b": "<", "a": 0}), 15),
            serde_json::json!({"a": 0, "c": 0})
        );
        // Exhaust context before truncating a citation that itself exceeds the line cap.
        let capped = preview_windows(&large, &[(1, 5001), (6000, 6000)], None);
        assert_eq!(
            capped[0]["lines"].as_array().expect("capped lines").len(),
            5000
        );
        let crowded = preview_windows(&large, &[(100, 2599), (3500, 5999)], None);
        assert_eq!(crowded[0]["start"], 100);
        assert_eq!(crowded[1]["start"], 3500);
        assert!(page.contains(&format!("\"head\":\"{head}\"")));
        assert!(page.contains("\"sha\":null"));
    }

    #[test]
    fn code_previews_cover_arrow_references_and_files_without_lines() {
        let repo = crate::testutil::TempRepo::new("arrow-previews");
        repo.write("cli.rs", "fn main() {}\n");
        repo.write("web.rs", &"line\n".repeat(24));
        repo.write("skills/a.md", "a\n");
        let base = repo.commit("code");
        repo.write("cli.rs", "fn main() { run() }\n");
        let head = repo.commit("new code");
        let md = repo.path().join(format!("{head}.md"));
        let flow = r#"```flow
{"nodes":{"c":{"label":"C","paths":["cli.rs","skills/"]},"w":{"label":"W","paths":["web.rs"]}},
 "tiers":[[{"name":"code","ids":["c","w"]}]],
 "edges":[["c","w","calls",null,["web.rs:13"]]]}
```"#;
        std::fs::write(&md, format!("# T\n{flow}\n## Flow\n### Before\n{flow}\n"))
            .expect("write overview");
        repo.write(
            &format!("{head}.json"),
            &serde_json::json!({"base": base}).to_string(),
        );
        let out = render_page(&Git::new(repo.path()), &md, true).expect("render page");
        let page = std::fs::read_to_string(out).expect("read page");
        let json = page
            .split_once("id=\"code\">")
            .expect("code data block")
            .1
            .split_once("</script>")
            .expect("closed data block")
            .0;
        let snippets: Value = serde_json::from_str(json).expect("snippet JSON");
        let mut keys: Vec<_> = snippets
            .as_object()
            .expect("snippet map")
            .keys()
            .cloned()
            .collect();
        keys.sort_unstable();
        let mut want = vec![
            format!("{base}:cli.rs"),
            format!("{base}:web.rs"),
            format!("{head}:cli.rs"),
            format!("{head}:web.rs"),
        ];
        want.sort_unstable();
        assert_eq!(keys, want);
        assert_eq!(
            snippets[format!("{head}:cli.rs")],
            serde_json::json!([{"start": 1, "lines": ["fn main() { run() }"], "whole": true,
                "hl": [[0, 2, "k", 3, 4, "f", 12, 3, "f"]]}])
        );
        assert_eq!(
            snippets[format!("{head}:web.rs")][0]["lines"]
                .as_array()
                .map(Vec::len),
            Some(24)
        );
    }

    #[test]
    fn flow_boxes_are_checked_like_the_text() {
        let repo = crate::testutil::TempRepo::new("flow-box-checks");
        repo.write("web.rs", &"line\n".repeat(24));
        let base = repo.commit("base");
        repo.write("web.rs", &"line\n".repeat(25));
        let head = repo.commit("head");
        let md = repo.path().join(format!("{head}.md"));
        let flow = r#"```flow
{"nodes":{"w":{"label":"W","n":"N9","paths":["missing.rs","web.rs:99","web.rs:3-2"]}},
 "tiers":[[{"name":"code","ids":["w"]}]],
 "edges":[["w","w","calls",null,["missing.rs:2"]]]}
```"#;
        std::fs::write(&md, format!("# T\n{flow}\n")).expect("write overview");
        repo.write(
            &format!("{head}.json"),
            &serde_json::json!({"base": base, "nodes": [{"id": "N1"}]}).to_string(),
        );
        let err = render_page(&Git::new(repo.path()), &md, true).expect_err("bad boxes");
        let short = &head[..10];
        let got = err.to_string();
        for want in [
            "flow box N9 is not a node in the map".to_owned(),
            format!("flow box `missing.rs`: no such file at {short}"),
            format!("flow box `web.rs:99`: the file has 25 lines at {short}"),
            "flow box `web.rs:3-2`: the range is reversed".to_owned(),
            format!("flow box `missing.rs:2`: no such file at {short}"),
        ] {
            assert!(got.contains(&want), "{want} in {got}");
        }
    }

    #[test]
    fn a_flow_box_may_cite_a_file_with_a_space() {
        let repo = crate::testutil::TempRepo::new("flow-box-space");
        repo.write("cost estimate.ts", "a\nb\n");
        let base = repo.commit("base");
        repo.write("cost estimate.ts", "a\nc\n");
        let head = repo.commit("head");
        let md = repo.path().join(format!("{head}.md"));
        let flow = r#"```flow
{"nodes":{"c":{"label":"C","paths":["cost estimate.ts:1-2","cost estimate.ts"]}},
 "tiers":[[{"name":"code","ids":["c"]}]],
 "edges":[["c","c","calls",null,["cost estimate.ts:2"]]]}
```"#;
        std::fs::write(&md, format!("# T\n{flow}\n")).expect("write overview");
        repo.write(
            &format!("{head}.json"),
            &serde_json::json!({"base": base, "nodes": [{"id": "N1"}]}).to_string(),
        );
        render_page(&Git::new(repo.path()), &md, true).expect("a path with a space is a file");
    }

    #[test]
    fn before_references_are_not_checked_at_head_when_the_map_is_elsewhere() {
        let repo = crate::testutil::TempRepo::new("flow-box-no-map");
        repo.write("gone.rs", "a\n");
        repo.write("kept.rs", "a\n");
        repo.commit("base");
        std::fs::remove_file(repo.path().join("gone.rs")).expect("remove gone.rs");
        repo.write("kept.rs", "b\n");
        let head = repo.commit("head");
        let md = repo.path().join(format!("{head}.review.md"));
        let flow = |paths: &str| {
            format!(
                "```flow\n{{\"nodes\":{{\"g\":{{\"label\":\"G\",\"paths\":[{paths}]}}}},\"tiers\":[[{{\"name\":\"code\",\"ids\":[\"g\"]}}]],\"edges\":[]}}\n```"
            )
        };
        std::fs::write(
            &md,
            format!(
                "# T\n\n## Flow\n\n### Before: old\n\n1. old code in `gone.rs:1`\n\n{}\n\n### After: new\n\n{}\n",
                flow("\"gone.rs:1\""),
                flow("\"kept.rs:1\"")
            ),
        )
        .expect("write overview");
        render_page(&Git::new(repo.path()), &md, true).expect("the base is unknown");
    }

    #[test]
    fn explorer_steps_are_checked_at_their_side() {
        let repo = TempRepo::new("explorer-sides");
        let md = pr_fixture(&repo);
        let base = repo.git(&["rev-parse", "HEAD~1"]);
        let head = repo.git(&["rev-parse", "HEAD"]);
        let flow = |box_json: &str| {
            format!(
                "```flow\n{{\"nodes\":{{\"a\":{box_json}}},\"tiers\":[[{{\"name\":\"code\",\"ids\":[\"a\"]}}]],\"edges\":[]}}\n```"
            )
        };
        let page = |before_at: &str, after_at: &str| {
            format!(
                "# T\n\n## Flow\n### Before: old\n{}\n### After: new\n{}\n\n## Path explorer\n```explorer\n{}\n```\n",
                flow(r#"{"label":"A","paths":["src/app.rs:1"]}"#),
                flow(r#"{"label":"A","n":"N1","paths":["src/app.rs:2"]}"#),
                serde_json::json!({
                    "inputs": [{ "name": "side", "options": { "before": "Before", "after": "After" } }],
                    "paths": [
                        { "when": { "side": "before" }, "steps": [{ "box": "a", "text": "reads", "at": before_at }] },
                        { "when": { "side": "after" }, "outcome": "New line",
                          "steps": [{ "box": "a", "text": "writes", "at": after_at, "n": "N1" }] }
                    ]
                })
            )
        };
        let git = Git::new(repo.path());
        std::fs::write(&md, page("src/app.rs:5", "src/app.rs:9")).expect("write overview");
        let err = render_page(&git, &md, false)
            .expect_err("both steps cite past the end of the file")
            .to_string();
        assert_eq!(
            err.lines().skip(1).collect::<Vec<_>>(),
            [
                format!(
                    "  explorer block at line 14: path 1, step 1: `src/app.rs:5`: the file has 2 lines at {}",
                    &base[..10]
                ),
                format!(
                    "  explorer block at line 14: path 2, step 1: `src/app.rs:9`: the file has 2 lines at {}",
                    &head[..10]
                ),
            ]
        );
        std::fs::write(&md, page("src/app.rs:2", "src/app.rs:2")).expect("write overview");
        let html = render_page(&git, &md, false).expect("a valid explorer renders");
        let html = std::fs::read_to_string(html).expect("read page");
        assert!(
            html.contains("```explorer"),
            "the block reaches the page script"
        );
    }

    #[test]
    fn every_explorer_fence_the_page_draws_is_checked() {
        let repo = TempRepo::new("explorer-fences");
        repo.write("a.rs", "fn a() {}\n\n");
        let head = repo.commit("head");
        let md = repo.path().join("codebase.md");
        let explorer = serde_json::json!({
            "inputs": [{ "name": "x", "options": { "p": "P", "q": "Q" } }],
            "paths": [
                { "when": { "x": "p" }, "steps": [{ "box": "a", "text": "reads", "at": "a.rs:2" }] },
                { "when": { "x": "q" }, "steps": [{ "box": "a", "text": "reads", "at": "a.rs" }] }
            ]
        });
        std::fs::write(
            &md,
            format!(
                "# Codebase overview\nref main · sha {head}\n\n## Architecture\n```flow\n{{\"nodes\":{{\"a\":{{\"label\":\"A\",\"paths\":[\"a.rs:1\"]}}}},\"tiers\":[[{{\"name\":\"m\",\"ids\":[\"a\"]}}]],\"edges\":[]}}\n```\n\n## Path explorer\n~~~explorer json\n{explorer}\n~~~\n"
            ),
        )
        .expect("write overview");
        let err = render_page(&Git::new(repo.path()), &md, true)
            .expect_err("a tilde fence with an info string is still checked")
            .to_string();
        assert_eq!(
            err.lines().skip(1).collect::<Vec<_>>(),
            [
                format!(
                    "  explorer block at line 10: path 1, step 1: `a.rs:2`: line 2 is blank or only punctuation at {}; did you mean `a.rs:1`?",
                    &head[..10]
                ),
                "  explorer block at line 10: path 2, step 1: `a.rs` is not a `path:line`"
                    .to_owned(),
            ]
        );
    }

    #[test]
    fn a_page_has_one_walk() {
        let repo = TempRepo::new("two-walks");
        repo.write("a.rs", "fn a() {}\n");
        let head = repo.commit("head");
        let md = repo.path().join("codebase.md");
        let flow = r#"{"nodes":{"a":{"label":"A"}},"tiers":[[{"name":"m","ids":["a"]}]]}"#;
        let walk = r#"{"paths":[{"steps":[{"box":"a","text":"reads","at":"a.rs:1"}]}]}"#;
        std::fs::write(
            &md,
            format!(
                "# T\nmain · sha {head}\n\n```flow\n{flow}\n```\n```explorer\n{walk}\n```\n```explorer\n{walk}\n```\n"
            ),
        )
        .expect("write overview");
        let err = render_page(&Git::new(repo.path()), &md, true)
            .expect_err("two walks would share one diagram")
            .to_string();
        assert_eq!(
            err.lines().skip(1).collect::<Vec<_>>(),
            ["  explorer block at line 10: a page has one walk, and it is at line 7"]
        );
    }

    #[test]
    fn a_line_citation_must_point_at_code() {
        let repo = crate::testutil::TempRepo::new("blank-line");
        repo.write("a.rs", "fn a() {}\n\nfn b() {\n}\n");
        let head = repo.commit("head");
        let md = repo.path().join(format!("{head}.review.md"));
        std::fs::write(
            &md,
            "# T\n\n1. `a.rs:2` and `a.rs:4`; `a.rs:3` and `a.rs:2-3` are fine\n\n```flow\n{\"nodes\":{\"a\":{\"label\":\"A\",\"paths\":[\"a.rs:4\"]},\"b\":{\"label\":\"B\",\"paths\":[\"a.rs:3\"]}},\"tiers\":[[{\"name\":\"code\",\"ids\":[\"a\",\"b\"]}]],\"edges\":[[\"b\",\"a\",\"calls\",null,[\"a.rs:4\"]]]}\n```\n",
        )
        .expect("write overview");
        let err = render_page(&Git::new(repo.path()), &md, true)
            .expect_err("a reference to a blank line or a lone brace is refused, a box site is not")
            .to_string();
        let short = &head[..10];
        assert_eq!(
            err.lines().skip(1).collect::<Vec<_>>(),
            [
                format!(
                    "  flow box `a.rs:4`: line 4 is blank or only punctuation at {short}; did you mean `a.rs:3`?"
                ),
                format!(
                    "  line 3: `a.rs:2`: line 2 is blank or only punctuation at {short}; did you mean `a.rs:3`?"
                ),
                format!(
                    "  line 3: `a.rs:4`: line 4 is blank or only punctuation at {short}; did you mean `a.rs:3`?"
                ),
            ]
        );
    }

    #[test]
    fn page_checks() {
        let md = "# T\n\n## Flow\n### Before: x\n1. old `src/a.ts:9` (base)\n### After: y\n1. new `src/a.ts:9` (N1) and N7\n```flow\n{\"x\": \"N9 `src/zz.ts:1`\"}\n```\n## Notes\n- `src/gone.ts:3` and `src/a.ts:0`\n- ``src/a.ts:6`` and `src/a.ts:3-2`\n````md\n```\n`src/a.ts:99`\n````\n";
        let ids: HashSet<String> = ["N1".to_owned()].into();
        let file_at = |sha: &str, path: &str| match (sha, path) {
            ("base", "src/a.ts") => Some(Rc::from("x\n".repeat(10))),
            ("head", "src/a.ts") => Some(Rc::from("x\n".repeat(5))),
            _ => None,
        };
        let errs = check_page(
            md,
            Some(&ids),
            Some("head"),
            Some("base"),
            &file_at,
            &mut |_, _| {},
        );
        assert_eq!(
            errs,
            vec![
                "line 7: `src/a.ts:9`: the file has 5 lines at head",
                "line 7: N7 is not a node in the map",
                "line 12: `src/gone.ts:3`: no such file at head",
                "line 12: `src/a.ts:0`: the file has 5 lines at head",
                "line 13: `src/a.ts:6`: the file has 5 lines at head",
                "line 13: `src/a.ts:3-2`: the range is reversed",
            ]
        );
        assert_eq!(cited("http://x.io:80"), None);
        assert_eq!(cited("a.rs:3-12"), Some(("a.rs", 3, 12)));
        assert_eq!(cited("ratio:2"), None);
    }

    #[test]
    fn flow_checks() {
        let good = r#"```flow
{"nodes":{"a":{"label":"A","paths":["src/a.rs:1"]},"b":{"label":"B","kind":"existing store"}},
 "tiers":[[{"name":"ui","ids":["a"]}],[{"name":"db","ids":["b"]}]],
 "edges":[["a","b","write","added"]]}
```"#;
        assert!(check_flows(good).is_empty(), "{:?}", check_flows(good));
        let bad = r#"```flow
{"nodes":{"a":{"label":"A","kind":"weird","paths":"x"},"c":{}},
 "tiers":[[{"name":"ui","ids":["a","z"]}]],
 "edges":[["a","b"],["a","a","x","bold"]]}
```
```flow
{nope
```
```flow
{}"#;
        let errs = check_flows(bad).join("\n");
        for want in [
            "unknown kind \"weird\"",
            "\"paths\" must be a list",
            "node c needs a \"label\"",
            "lane ui: no node z",
            "node c is in no lane",
            "both ends must be placed",
            "unknown style \"bold\"",
            "line 6: not valid JSON",
            "line 9: not closed",
        ] {
            assert!(errs.contains(want), "missing {want:?} in\n{errs}");
        }
    }

    #[test]
    fn a_diagram_keeps_to_few_boxes_and_short_labels() {
        let flow = |boxes: usize, arrows: usize, label: &str, arrow: &str| {
            let ids: Vec<String> = (0..boxes).map(|i| format!("b{i}")).collect();
            let nodes: serde_json::Map<String, Value> = ids
                .iter()
                .map(|id| {
                    (
                        id.clone(),
                        serde_json::json!({ "label": label, "sym": "a::b" }),
                    )
                })
                .collect();
            let spec = serde_json::json!({
                "nodes": nodes,
                "tiers": [[{ "name": "code", "ids": ids }]],
                "edges": vec![serde_json::json!(["b0", "b1", arrow]); arrows]
            });
            check_flows(&format!("```flow\n{spec}\n```"))
        };
        assert_eq!(
            flow(9, 10, "one two three four five", "one two three"),
            Vec::<String>::new()
        );
        assert_eq!(
            flow(10, 11, "A", "calls"),
            [
                "flow block at line 1: the diagram has 10 boxes, the limit is 9",
                "flow block at line 1: the diagram has 11 arrows, the limit is 10",
            ]
        );
        assert_eq!(
            flow(2, 1, "one two three four five six", "one two three four"),
            [
                "flow block at line 1: node b0: \"label\" has 6 words, the limit is 5",
                "flow block at line 1: node b1: \"label\" has 6 words, the limit is 5",
                "flow block at line 1: edge b0 → b1: the label has 4 words, the limit is 3",
            ]
        );
    }

    #[test]
    fn the_opening_sentence_is_short_and_in_everyday_words() {
        let page = |text: &str| format!("# T\n\n## In one sentence\n{text}\n\n## Example\n`a.rs`");
        let words = vec!["word"; 25].join(" ");
        let check = |text: &str| {
            check_sentence(&page(text), 25, &|word| {
                ["src/page.rs", "N2"].contains(&word)
            })
        };
        assert_eq!(check(&words), Vec::<String>::new());
        assert_eq!(
            check("Runs on Deno/Node.js at https://acme.com, in N26 or light/dark, by 10.30:45."),
            Vec::<String>::new()
        );
        assert_eq!(
            check(&format!("{words}\n#more")),
            ["\"In one sentence\" has 26 words, the limit is 25"]
        );
        assert_eq!(
            check("Runs `x` in src/page.rs, (N2), a.rs:3, page::run and check_page()."),
            [
                "\"In one sentence\" has code: say it in everyday words",
                "\"In one sentence\" names src/page.rs: say it in everyday words",
                "\"In one sentence\" names N2: say it in everyday words",
                "\"In one sentence\" names a.rs:3: say it in everyday words",
                "\"In one sentence\" names page::run: say it in everyday words",
                "\"In one sentence\" names check_page: say it in everyday words",
            ]
        );
    }

    #[test]
    fn example_cards_are_checked_at_their_side_and_carry_their_picture() {
        let repo = TempRepo::new("example-cards");
        let md = pr_fixture(&repo);
        let base = repo.git(&["rev-parse", "HEAD~1"]);
        let head = repo.git(&["rev-parse", "HEAD"]);
        repo.write("shot.gif", "GIF89a");
        repo.write("shot.svg", "\u{FEFF}\n<svg/>");
        let with_picture = repo.commit("add a picture");
        let scene = r#"{"icon":"page","text":"You get a page"}"#;
        let page = |sha: &str, before: &str, image: &str| {
            format!(
                "# T\nmain · sha {sha}\n## In one sentence\nIt works.\n```picture\n[{scene},{scene},{scene}]\n```\n## Example\n```example\n{}\n```\n",
                serde_json::json!([
                    { "tag": "Before", "side": "before", "code": "old", "at": before },
                    { "tag": "After", "side": "after", "image": image, "alt": "The page", "at": "src/app.rs:2" }
                ])
            )
        };
        let git = Git::new(repo.path());
        std::fs::write(&md, page(&head, "src/app.rs:9", "shot.gif")).expect("write overview");
        let err = render_page(&git, &md, false)
            .expect_err("no such line at the base, no such picture at the head")
            .to_string();
        assert_eq!(
            err.lines().skip(1).collect::<Vec<_>>(),
            [
                format!(
                    "  example block at line 9: card 1: `src/app.rs:9`: the file has 2 lines at {}",
                    &base[..10]
                ),
                format!(
                    "  example block at line 9: card 2: `shot.gif`: no such file at {}",
                    &head[..10]
                ),
            ]
        );
        let before_picture = page(&head, "src/app.rs:1", "was.gif")
            .replace(r#""side":"after""#, r#""side":"before""#);
        std::fs::write(&md, before_picture).expect("write overview");
        let html = render_page(&git, &md, false).expect("a PR can add a Before picture");
        let html = std::fs::read_to_string(html).expect("read page");
        let picture = format!(r#""{head}:was.gif":"data:image/gif"#);
        assert!(html.contains(&picture), "it is read at the head");
        let codebase = repo.path().join("codebase.md");
        repo.write("lfs.png", "version https://git-lfs.github.com/spec/v1\n");
        let with_pointer = repo.commit("add a picture kept in Git LFS");
        std::fs::write(&codebase, page(&with_pointer, "src/app.rs:1", "lfs.png"))
            .expect("write overview");
        let err = render_page(&git, &codebase, false)
            .expect_err("a codebase page has no base, and a pointer is no picture")
            .to_string();
        assert_eq!(
            err.lines().skip(1).collect::<Vec<_>>(),
            [
                "  example block at line 9: card 1: `src/app.rs:1`: no base commit to read it at",
                "  example block at line 9: card 2: `lfs.png` holds no png picture (a file kept in Git LFS is only a pointer)",
            ]
        );
        let valid =
            page(&with_picture, "src/app.rs:1", "shot.gif").replace(r#""side":"before","#, "");
        std::fs::write(
            &codebase,
            valid
                .replace("## In one sentence", "## In one sentense")
                .replace("```picture", "```text"),
        )
        .expect("write overview");
        let err = render_page(&git, &codebase, false)
            .expect_err("a misspelled heading would skip the sentence's limits")
            .to_string();
        assert_eq!(
            err.lines().skip(1).collect::<Vec<_>>(),
            [
                "  example block at line 9: the page has no text under `## In one sentence`",
                "  example block at line 9: the page has no `picture` block above it",
            ]
        );
        let pictures = valid.replace(
            "## Example",
            &format!("## Other\n```picture\n[{scene},{scene},{scene}]\n```\n## Example"),
        );
        std::fs::write(&codebase, pictures).expect("write overview");
        let err = render_page(&git, &codebase, false)
            .expect_err("a second picture, away from the sentence")
            .to_string();
        assert_eq!(
            err.lines().skip(1).collect::<Vec<_>>(),
            ["  picture block at line 9: a page has one, under `## In one sentence`"]
        );
        std::fs::write(&codebase, &valid).expect("write overview");
        let html = render_page(&git, &codebase, false).expect("a valid example renders");
        let html = std::fs::read_to_string(html).expect("read page");
        let picture = format!(r#""{with_picture}:shot.gif":"data:image/gif;base64,R0lGODlh""#);
        assert!(html.contains(&picture), "the page holds the picture");
        std::fs::write(&codebase, valid.replace("shot.gif", "shot.svg")).expect("write overview");
        render_page(&git, &codebase, false).expect("an SVG may open with a byte order mark");
    }

    #[test]
    fn flow_group_ids_must_belong_to_their_lane() {
        let md = r#"```flow
{"nodes":{"a":{"label":"A"},"b":{"label":"B"}},
 "tiers":[[{"name":"ui","ids":["a"],"groups":[{"name":"fees","ids":["b"]}]}],
          [{"name":"db","ids":["b"]}]]}
```"#;
        assert_eq!(
            check_flows(md),
            ["flow block at line 1: lane ui, group fees: node b is not in lane"]
        );
    }

    fn strip_css_comments(css: &str) -> String {
        let mut out = String::with_capacity(css.len());
        let mut rest = css;
        while let Some(start) = rest.find("/*") {
            out.push_str(&rest[..start]);
            let Some(end) = rest[start + 2..].find("*/") else {
                break;
            };
            rest = &rest[start + 2 + end + 2..];
        }
        out.push_str(rest);
        out
    }

    fn css_rules(css: &str) -> Vec<(String, String)> {
        let css = strip_css_comments(css);
        let mut rules = Vec::new();
        let mut rest = css.as_str();
        while let Some(open) = rest.find('{') {
            let selector = rest[..open].trim().to_string();
            let Some(close) = rest[open + 1..].find('}') else {
                break;
            };
            let body = rest[open + 1..open + 1 + close].to_string();
            rules.push((selector, body));
            rest = &rest[open + 1 + close + 1..];
        }
        rules
    }

    fn css_decls(body: &str) -> HashMap<String, String> {
        let mut decls = HashMap::new();
        for part in body.split(';') {
            let Some((name, value)) = part.split_once(':') else {
                continue;
            };
            let name = name.trim();
            if name.starts_with("--") {
                decls.insert(name.to_string(), value.trim().to_string());
            }
        }
        decls
    }

    fn split_css_args(args: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut depth = 0i32;
        let mut start = 0;
        for (i, ch) in args.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    out.push(&args[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        out.push(&args[start..]);
        out
    }

    fn css_hex(value: &str) -> [f64; 3] {
        let hex = value
            .strip_prefix('#')
            .unwrap_or_else(|| panic!("bad color `{value}`"));
        let hex: String = match hex.len() {
            3 => hex.chars().flat_map(|c| [c, c]).collect(),
            6 => hex.to_string(),
            _ => panic!("bad color `{value}`"),
        };
        let channel = |i: usize| {
            u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).expect("hex channel") as f64 / 255.0
        };
        [channel(0), channel(1), channel(2)]
    }

    fn resolve_mix_item(
        item: &str,
        light: bool,
        tokens: &HashMap<String, String>,
        depth: u8,
    ) -> ([f64; 3], Option<f64>) {
        let item = item.trim();
        let (expr, pct) = match item.rfind(char::is_whitespace) {
            Some(i) if item[i + 1..].ends_with('%') => (
                item[..i].trim(),
                Some(item[i + 1..item.len() - 1].parse::<f64>().expect("percent")),
            ),
            _ => (item, None),
        };
        (resolve_css_color(expr, light, tokens, depth), pct)
    }

    fn resolve_css_color(
        value: &str,
        light: bool,
        tokens: &HashMap<String, String>,
        depth: u8,
    ) -> [f64; 3] {
        assert!(depth < 16, "color expression is too deep: {value}");
        let value = value.trim();
        if let Some(inner) = value
            .strip_prefix("light-dark(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let args = split_css_args(inner);
            assert_eq!(args.len(), 2, "bad light-dark(): {value}");
            return resolve_css_color(args[usize::from(!light)], light, tokens, depth + 1);
        }
        if let Some(inner) = value
            .strip_prefix("color-mix(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let args = split_css_args(inner);
            assert!(
                args.len() == 3 && args[0].trim() == "in srgb",
                "bad color-mix(): {value}"
            );
            let (c1, p1) = resolve_mix_item(args[1], light, tokens, depth + 1);
            let (c2, p2) = resolve_mix_item(args[2], light, tokens, depth + 1);
            let (w1, w2) = match (p1, p2) {
                (None, None) => (50.0, 50.0),
                (Some(p), None) => (p, 100.0 - p),
                (None, Some(p)) => (100.0 - p, p),
                (Some(a), Some(b)) => (a, b),
            };
            let t = w1 / (w1 + w2);
            return [
                c1[0] * t + c2[0] * (1.0 - t),
                c1[1] * t + c2[1] * (1.0 - t),
                c1[2] * t + c2[2] * (1.0 - t),
            ];
        }
        if let Some(inner) = value.strip_prefix("var(").and_then(|s| s.strip_suffix(')')) {
            let name = inner.split(',').next().expect("var name").trim();
            let token = tokens
                .get(name)
                .unwrap_or_else(|| panic!("missing token `{name}` in `{value}`"));
            return resolve_css_color(token, light, tokens, depth + 1);
        }
        css_hex(value)
    }

    fn css_luminance(c: [f64; 3]) -> f64 {
        let channel = |x: f64| {
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c[0]) + 0.7152 * channel(c[1]) + 0.0722 * channel(c[2])
    }

    fn css_token_ratio(tokens: &HashMap<String, String>, light: bool, a: &str, b: &str) -> f64 {
        let get = |name: &str| {
            let key = format!("--{name}");
            let value = tokens.get(&key).unwrap_or_else(|| panic!("missing {key}"));
            resolve_css_color(value, light, tokens, 0)
        };
        let (l1, l2) = (css_luminance(get(a)), css_luminance(get(b)));
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Plain and each built-in palette, by name, with the tokens it leaves out taken from Plain.
    fn builtin_palettes() -> Vec<(String, HashMap<String, String>)> {
        let rules = css_rules(include_str!("../assets/styles/tokens.css"));
        let base = rules
            .into_iter()
            .find(|(selector, _)| selector == ":root")
            .map(|(_, body)| css_decls(&body))
            .expect("tokens.css :root rule");
        let mut palettes: Vec<(String, HashMap<String, String>)> =
            vec![("plain".to_string(), base.clone())];
        let theme_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes");
        let mut files: Vec<PathBuf> = std::fs::read_dir(&theme_dir)
            .expect("read assets/themes")
            .map(|entry| entry.expect("theme entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "css"))
            .collect();
        files.sort();
        assert!(!files.is_empty(), "no built-in theme files");
        for path in files {
            let css = std::fs::read_to_string(&path).expect("read theme file");
            let file_name = path.file_name().expect("theme file name").to_string_lossy();
            assert!(
                STYLE.contains(css.as_str()),
                "{file_name} is not included in STYLE"
            );
            for (selector, body) in css_rules(&css) {
                let Some(name) = selector
                    .split("data-palette=\"")
                    .nth(1)
                    .and_then(|rest| rest.split('"').next())
                else {
                    continue;
                };
                let mut tokens = base.clone();
                tokens.extend(css_decls(&body));
                palettes.push((name.to_string(), tokens));
            }
        }
        palettes
    }

    #[test]
    fn builtin_palettes_have_soft_light_surfaces() {
        for (name, tokens) in builtin_palettes() {
            for (surface, max) in [("bg", 0.75), ("card", 0.82), ("popover", 0.87)] {
                let color = resolve_css_color(&format!("var(--{surface})"), true, &tokens, 0);
                let luminance = css_luminance(color);
                assert!(
                    luminance <= max,
                    "{name} (light): --{surface} has luminance {luminance:.2}, above {max}"
                );
            }
        }
    }

    #[test]
    fn builtin_palettes_meet_text_contrast() {
        let pairs = [
            ("fg", "bg"),
            ("fg", "card"),
            ("fg", "popover"),
            ("fg", "secondary"),
            ("accent", "bg"),
            ("accent", "card"),
            ("accent", "popover"),
            ("muted", "bg"),
            ("muted", "card"),
            ("muted", "popover"),
            ("link", "bg"),
            ("link", "card"),
            ("link", "popover"),
            ("ok", "card"),
            ("ok", "ok-bg"),
            ("warn", "card"),
            ("warn", "warn-bg"),
            ("bad", "card"),
            ("bad", "bad-bg"),
            ("id", "card"),
            ("id", "id-bg"),
            ("on-hl", "hl"),
            ("hl", "card"),
            ("hl", "bg"),
        ];
        for (name, tokens) in &builtin_palettes() {
            for (light, mode) in [(true, "light"), (false, "dark")] {
                for (fg, bg) in pairs {
                    let ratio = css_token_ratio(tokens, light, fg, bg);
                    assert!(
                        ratio >= 4.5,
                        "{name} ({mode}): --{fg} on --{bg} is {ratio:.2}:1, below 4.5:1"
                    );
                }
            }
        }
    }
}
