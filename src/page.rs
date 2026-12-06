//! `overview-me page`: a store markdown file (PR, codebase or feature overview)
//! as a standalone HTML page, for the browser or a Claude artifact.
//!
//! The page itself is `assets/overview.html` with `assets/styles/` and `assets/scripts/` inlined,
//! compiled in (see `assets/README.md`). It styles the markdown as a review
//! sheet, links `path:line` code spans to the forge with embedded code previews, puts
//! "### Before" and "### After" side by side, and draws ```` ```flow ```` blocks as lane
//! diagrams: hovering a box traces its edges, clicking it shows its file paths with copy buttons.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::git::Git;
use crate::map::read_json;
use crate::validate::{is_numbered, is_sha};

const PREVIEW_BUDGET: usize = 8 * 1024 * 1024;
const TEMPLATE: &str = include_str!("../assets/overview.html");
/// The page stylesheet, in cascade order.
const STYLE: &str = concat!(
    include_str!("../assets/styles/tokens.css"),
    include_str!("../assets/themes/catppuccin.css"),
    include_str!("../assets/themes/gruvbox.css"),
    include_str!("../assets/themes/rose-pine.css"),
    include_str!("../assets/themes/solarized.css"),
    include_str!("../assets/styles/base.css"),
    include_str!("../assets/styles/lists.css"),
    include_str!("../assets/styles/tables.css"),
    include_str!("../assets/styles/compare.css"),
    include_str!("../assets/styles/flow.css"),
    include_str!("../assets/styles/toc.css"),
    include_str!("../assets/styles/panel.css"),
    include_str!("../assets/styles/buttons.css"),
    include_str!("../assets/styles/code.css"),
);
/// The page script: parts of one module scope, in run order.
const SCRIPT: &str = concat!(
    include_str!("../assets/scripts/core.js"),
    include_str!("../assets/scripts/header.js"),
    include_str!("../assets/scripts/palette.js"),
    include_str!("../assets/scripts/sections.js"),
    include_str!("../assets/scripts/toc.js"),
    include_str!("../assets/scripts/compare.js"),
    include_str!("../assets/scripts/lists.js"),
    include_str!("../assets/scripts/tables.js"),
    include_str!("../assets/scripts/node-ids.js"),
    include_str!("../assets/scripts/forge.js"),
    include_str!("../assets/scripts/icons.js"),
    include_str!("../assets/scripts/copy.js"),
    include_str!("../assets/scripts/prefs.js"),
    include_str!("../assets/scripts/panel-resize.js"),
    include_str!("../assets/scripts/side-panel.js"),
    include_str!("../assets/scripts/code-preview.js"),
    include_str!("../assets/scripts/references.js"),
    include_str!("../assets/scripts/flow.js"),
    include_str!("../assets/scripts/mermaid.js"),
);

const NODE_KINDS: [&str; 4] = ["existing", "added", "removed", "store"];
const EDGE_STYLES: [&str; 3] = ["dashed", "added", "removed"];

pub(crate) fn header_sha(text: &str) -> Option<&str> {
    text.split_whitespace().skip_while(|w| *w != "sha").nth(1)
}

/// Writes the page for `md` to `out` (default: `md` with an `.html` extension) and returns it.
/// With `unpushed`, the head is not on the remote, so only references under Before (at the
/// map's base) link to the forge.
///
/// # Errors
/// When a ```` ```flow ```` block is invalid (every problem is listed), a theme holds
/// `</style`, or a file cannot be read or written.
pub fn run(
    git: &Git,
    md: &Path,
    out: Option<PathBuf>,
    unpushed: bool,
    themes: &[PathBuf],
) -> Result<PathBuf> {
    let themes = read_themes(themes)?;
    let text = std::fs::read_to_string(md).with_context(|| format!("reading {}", md.display()))?;
    let name = md.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let head = name.split('.').next().filter(|s| is_sha(s));
    let flows: Option<Value> =
        head.and_then(|s| read_json(&md.with_file_name(format!("{s}.flow.json"))).ok());
    let (text, mut errs) = expand_flows(&text, flows.as_ref());
    // `<head>.review.md`, `<head>.md`: references point at head; Before ones at the map's base.
    let map: Option<Value> =
        head.and_then(|s| read_json(&md.with_file_name(format!("{s}.json"))).ok());
    let base = map
        .as_ref()
        .and_then(|v| v.get("base")?.as_str().map(str::to_owned));
    let known = map.as_ref().map(|v| {
        let ids = |key: &str| -> HashSet<String> {
            v[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| n["id"].as_str().map(str::to_owned))
                .collect()
        };
        Known {
            nodes: ids("nodes"),
            criteria: ids("criteria"),
        }
    });
    // A codebase or feature overview names its commit in the header: "sha <40 hex>".
    let cited_at = head
        .or_else(|| header_sha(&text).filter(|s| is_sha(s)))
        .map(str::to_owned);
    let cache: RefCell<HashMap<(String, String), Option<String>>> = RefCell::default();
    let lines_at = |at: &str, path: &str| {
        cache
            .borrow_mut()
            .entry((at.to_owned(), path.to_owned()))
            .or_insert_with(|| git.show(at, path))
            .as_ref()
            .map(|t| t.lines().count())
    };
    let mut citations = Vec::new();
    let page_errs = check_page(
        &text,
        known.as_ref(),
        cited_at.as_deref(),
        base.as_deref(),
        &lines_at,
        &mut |at, span| citations.push((at.to_owned(), span.to_owned())),
    );
    let mut flow_errs = Vec::new();
    errs.extend(walk_flows(&text, &mut |in_before, spec| {
        if let Some(known) = &known {
            let boxes = spec["nodes"]
                .as_object()
                .into_iter()
                .flat_map(|n| n.values());
            for id in boxes.filter_map(|n| n["n"].as_str()) {
                if !known.nodes.contains(id) {
                    flow_errs.push(format!("flow box {id} is not a node in the map"));
                }
            }
        }
        let at = if in_before {
            base.as_deref()
        } else {
            cited_at.as_deref()
        };
        if let Some(at) = at {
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
            for span in boxes.chain(arrows).filter_map(Value::as_str) {
                if path_lines(span).is_some() {
                    match citation_problem(span, at, &lines_at) {
                        Some(problem) => flow_errs.push(format!("flow box {problem}")),
                        None => citations.push((at.to_owned(), span.to_owned())),
                    }
                } else if !span.ends_with('/') {
                    match lines_at(at, span) {
                        Some(0) => {}
                        // A box's file without lines previews from its top; a short file is embedded whole.
                        Some(_) => citations.push((at.to_owned(), format!("{span}:1"))),
                        None => flow_errs
                            .push(format!("flow box `{span}`: no such file at {}", short(at))),
                    }
                }
            }
        }
    }));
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
    let page = render(
        &title,
        &text,
        forge.as_deref(),
        head.filter(|_| !unpushed),
        base.as_deref(),
        cited_at.as_deref(),
        &changed,
        &snippets,
        &themes,
    );
    std::fs::write(&out, page).with_context(|| format!("writing {}", out.display()))?;
    Ok(out)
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

pub struct Known {
    pub nodes: HashSet<String>,
    pub criteria: HashSet<String>,
}

fn short(sha: &str) -> &str {
    &sha[..10.min(sha.len())]
}

fn citation_problem(
    span: &str,
    sha: &str,
    lines_at: &dyn Fn(&str, &str) -> Option<usize>,
) -> Option<String> {
    let (path, from, last) = path_lines(span)?;
    let short = short(sha);
    match lines_at(sha, path) {
        None => Some(format!("`{span}`: no such file at {short}")),
        Some(_) if from > last => Some(format!("`{span}`: the range is reversed")),
        Some(n) if last > n || from == 0 => {
            Some(format!("`{span}`: the file has {n} lines at {short}"))
        }
        Some(_) => None,
    }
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

/// What a reader would trip over on the page: slots left to fill, `path:line` references that
/// point at no line (at `base` under "### Before", else at `head`), node ids the map does not
/// have, and open questions that cite neither code nor a criterion. `lines_at(sha, path)` gives
/// a file's line count, or `None` when the file is not there.
/// Calls `on_cited(sha, span)` for each reference that resolves to a line.
pub fn check_page(
    md: &str,
    known: Option<&Known>,
    head: Option<&str>,
    base: Option<&str>,
    lines_at: &dyn Fn(&str, &str) -> Option<usize>,
    on_cited: &mut dyn FnMut(&str, &str),
) -> Vec<String> {
    let mut errs = Vec::new();
    let (mut fences, mut in_before, mut section) = (Fences::default(), false, String::new());
    for (i, line) in md.lines().enumerate() {
        let at = format!("line {}", i + 1);
        if fences.fenced(line) {
            continue;
        }
        if let Some(h) = line.strip_prefix("## ") {
            section = h.trim().to_lowercase();
            in_before = false;
        } else if let Some(h) = line.strip_prefix("### ") {
            in_before = h.trim_start().to_lowercase().starts_with("before");
        }
        if let Some(j) = line.find(crate::render::SLOT) {
            let hint = line[j + crate::render::SLOT.len()..]
                .split("-->")
                .next()
                .unwrap_or_default()
                .trim();
            errs.push(format!("{at}: slot left to fill: {hint}"));
            continue;
        }
        let (code, prose) = spans(line);
        let sha = if in_before { base } else { head };
        if let Some(sha) = sha {
            for span in code.iter().filter(|s| cited(s).is_some()) {
                match citation_problem(span, sha, lines_at) {
                    Some(problem) => errs.push(format!("{at}: {problem}")),
                    None => on_cited(sha, span),
                }
            }
        }
        if let Some(known) = known {
            for word in prose.split(|c: char| !c.is_ascii_alphanumeric()) {
                if is_numbered(word, "N") && !known.nodes.contains(word) {
                    errs.push(format!("{at}: {word} is not a node in the map"));
                }
            }
        }
        if section == "open questions"
            && let Some(item) = list_item(line)
        {
            let cites_code = code
                .iter()
                .any(|s| cited(s).is_some() || sha.is_some_and(|sha| lines_at(sha, s).is_some()));
            let cites_id = prose
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .any(|w| {
                    (is_numbered(w, "REF-") && known.is_none_or(|k| k.criteria.contains(w)))
                        || (is_numbered(w, "N") && known.is_none_or(|k| k.nodes.contains(w)))
                });
            if !cites_code && !cites_id && item.trim() != "None." {
                errs.push(format!(
                    "{at}: an open question must cite `path:line`, a file, a node or a criterion: {item}"
                ));
            }
        }
    }
    errs
}

fn list_item(line: &str) -> Option<&str> {
    if let Some(item) = ["- ", "* ", "+ "].iter().find_map(|m| line.strip_prefix(m)) {
        return Some(item);
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &line[digits..];
    (digits > 0)
        .then(|| rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")))
        .flatten()
}

/// Replaces each ```` ```flow ```` block that holds only `@before` or `@after` with that
/// diagram from the `overview-me flow` file, and lists the blocks it could not fill.
pub fn expand_flows(md: &str, flows: Option<&Value>) -> (String, Vec<String>) {
    let mut out = String::with_capacity(md.len());
    let mut errs = Vec::new();
    let lines: Vec<&str> = md.lines().collect();
    let mut fences = Fences::default();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let outside = fences.0.is_none();
        fences.fenced(line);
        let directive = lines
            .get(i + 1)
            .map(|l| l.trim())
            .filter(|l| matches!(*l, "@before" | "@after"));
        if outside
            && line.trim_end() == "```flow"
            && let Some(which) = directive
            && lines.get(i + 2).is_some_and(|l| l.trim_end() == "```")
        {
            let side = &which[1..];
            match flows.map(|f| f.get(side)) {
                None => errs.push(format!(
                    "line {}: {which} needs the flow file: run `overview-me flow <map>` first",
                    i + 1
                )),
                Some(None | Some(Value::Null)) => errs.push(format!(
                    "line {}: the flow file has no {side} diagram (the flow is new)",
                    i + 1
                )),
                Some(Some(spec)) => {
                    out.push_str("```flow\n");
                    out.push_str(&spec.to_string());
                    out.push_str("\n```\n");
                    fences = Fences::default();
                    i += 3;
                    continue;
                }
            }
        }
        out.push_str(line);
        out.push('\n');
        i += 1;
    }
    (out, errs)
}

/// Problems in the ```` ```flow ```` blocks of `md` (empty when all are valid).
#[cfg(test)]
pub fn check_flows(md: &str) -> Vec<String> {
    walk_flows(md, &mut |_, _| {})
}

fn walk_flows(md: &str, on_flow: &mut dyn FnMut(bool, &Value)) -> Vec<String> {
    let (mut in_before, mut fences) = (false, Fences::default());
    let mut errs = Vec::new();
    let mut block: Option<(usize, Vec<&str>)> = None;
    for (i, line) in md.lines().enumerate() {
        match &mut block {
            Some((start, lines)) => {
                if line.trim_end() == "```" {
                    if let Some(spec) = check_flow(&lines.join("\n"), *start, &mut errs) {
                        on_flow(in_before, &spec);
                    }
                    block = None;
                } else {
                    lines.push(line);
                }
            }
            None if fences.0.is_none() && line.trim_end() == "```flow" => {
                block = Some((i + 1, Vec::new()));
            }
            None => {
                if !fences.fenced(line) {
                    if line.starts_with("# ") || line.starts_with("## ") {
                        in_before = false;
                    } else if let Some(h) = line.strip_prefix("### ") {
                        in_before = h
                            .trim_start()
                            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                            .next()
                            .is_some_and(|word| word.eq_ignore_ascii_case("before"));
                    }
                }
            }
        }
    }
    if let Some((start, _)) = block {
        errs.push(format!("flow block at line {start}: not closed"));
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
    for (id, n) in nodes {
        if n.get("label").and_then(Value::as_str).is_none() {
            err(format!("node {id} needs a \"label\""));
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
    let edges = spec.get("edges").and_then(Value::as_array);
    for e in edges.map(Vec::as_slice).unwrap_or_default() {
        let end = |i: usize| e.get(i).and_then(Value::as_str);
        match (end(0), end(1)) {
            (Some(a), Some(b)) if placed.contains(&a) && placed.contains(&b) => {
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
            ":root[data-palette=\"mine\"] { --bg: red; }\n",
        );
        assert!(page.contains("<title>a&lt;b</title>"));
        assert!(page.contains(r#"{"a.rs":"\u003c/script>"}"#));
        assert!(!page.contains("{{CODE}}"));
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
        let out = run(&Git::new(repo.path()), &md, None, true, &[]).expect("render page");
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
        let out = run(&Git::new(repo.path()), &md, None, true, &[]).expect("render page");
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
        let err = run(&Git::new(repo.path()), &md, None, true, &[]).expect_err("bad boxes");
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
        run(&Git::new(repo.path()), &md, None, true, &[]).expect("a path with a space is a file");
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
        run(&Git::new(repo.path()), &md, None, true, &[]).expect("the base is unknown");
    }

    #[test]
    fn expands_flow_directives() {
        let flows =
            serde_json::json!({"before": null, "after": {"nodes": {}, "tiers": [], "edges": []}});
        let (out, errs) = expand_flows("a\n```flow\n@after\n```\nb\n", Some(&flows));
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(
            out,
            "a\n```flow\n{\"edges\":[],\"nodes\":{},\"tiers\":[]}\n```\nb\n"
        );
        let (_, errs) = expand_flows("```flow\n@before\n```\n", Some(&flows));
        assert!(errs[0].contains("no before diagram"), "{errs:?}");
        let (_, errs) = expand_flows("```flow\n@after\n```\n", None);
        assert!(errs[0].contains("run `overview-me flow"), "{errs:?}");
        let example = "~~~~md\n```flow\n@after\n```\n~~~~\n";
        assert_eq!(expand_flows(example, None), (example.to_owned(), vec![]));
    }

    #[test]
    fn page_checks() {
        let md = "# T\n\n## Flow\n### Before: x\n1. old `src/a.ts:9` (base)\n### After: y\n1. new `src/a.ts:9` (N1) and N7\n```flow\n{\"x\": \"N9 `src/zz.ts:1`\"}\n```\n## Open questions\n- REF-1 has no test.\n- does it scale?\n- `src/gone.ts:3` and `src/a.ts:0`\n- None.\n<!-- fill: feature name -->\n- Is `ready` set?\n- Is REF-9 done?\n1. Is this ready?\n2. ``src/a.ts:6`` and `src/a.ts:3-2`\n````md\n```\nexample\n````\n<!-- fill: after a fence -->\n+ Does this retry?\n  - a detail under it\n";
        let ids = Known {
            nodes: ["N1".to_owned()].into(),
            criteria: ["REF-1".to_owned()].into(),
        };
        let lines_at = |sha: &str, path: &str| match (sha, path) {
            ("base", "src/a.ts") => Some(10),
            ("head", "src/a.ts") => Some(5),
            _ => None,
        };
        let errs = check_page(
            md,
            Some(&ids),
            Some("head"),
            Some("base"),
            &lines_at,
            &mut |_, _| {},
        );
        assert_eq!(
            errs,
            vec![
                "line 7: `src/a.ts:9`: the file has 5 lines at head",
                "line 7: N7 is not a node in the map",
                "line 13: an open question must cite `path:line`, a file, a node or a criterion: does it scale?",
                "line 14: `src/gone.ts:3`: no such file at head",
                "line 14: `src/a.ts:0`: the file has 5 lines at head",
                "line 16: slot left to fill: feature name",
                "line 17: an open question must cite `path:line`, a file, a node or a criterion: Is `ready` set?",
                "line 18: an open question must cite `path:line`, a file, a node or a criterion: Is REF-9 done?",
                "line 19: an open question must cite `path:line`, a file, a node or a criterion: Is this ready?",
                "line 20: `src/a.ts:6`: the file has 5 lines at head",
                "line 20: `src/a.ts:3-2`: the range is reversed",
                "line 25: slot left to fill: after a fence",
                "line 26: an open question must cite `path:line`, a file, a node or a criterion: Does this retry?",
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
}
