//! `overview-me validate`: the map must agree with git.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};

use crate::facts::{self, Changes, Unit};
use crate::git::Git;
use crate::limits::{CAPTION_CHARS, over};
use crate::map::{ChangeMap, Node};
use crate::rules::{LANE_MAX, MAX_LANES, Rules};
use crate::symbols::{self, Parsed, Role};

/// Reads, deserializes and checks a map. Prints every problem; returns whether it is valid.
///
/// # Errors
/// When the file cannot be read or git fails. Schema and semantic problems are not errors.
pub fn run(git: &Git, rules: &Rules, path: &Path) -> Result<bool> {
    Ok(load(git, rules, path)?
        .is_some_and(|(map, changes)| check_loaded(git, path, &map, &changes)))
}

fn load(git: &Git, rules: &Rules, path: &Path) -> Result<Option<(ChangeMap, Changes)>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let map: ChangeMap = match serde_json::from_str(&text) {
        Ok(map) => map,
        Err(err) => {
            eprintln!("{}: schema: {err}", path.display());
            return Ok(None);
        }
    };
    // base and head reach git: only full shas of real commits may pass, before any other call.
    for (name, sha) in [("base", &map.base), ("head", &map.head)] {
        if !is_commit(git, sha) {
            eprintln!(
                "{}: {name} must be the full sha of a commit, got {sha:?}",
                path.display()
            );
            return Ok(None);
        }
    }
    if let Ok(store) = git.store() {
        prune_store(&store, &map.head, path);
    }
    let changes = facts::changes_in(git, rules, &map.base, &map.head, map.path.as_deref())?;
    Ok(Some((map, changes)))
}

fn check_loaded(git: &Git, path: &Path, map: &ChangeMap, changes: &Changes) -> bool {
    let read_head = |file: &str| git.show(&map.head, file);
    let (problems, warnings) = check(map, changes, &read_head);
    for w in warnings.into_iter().chain(weak_edges(map, &read_head)) {
        eprintln!("warning: {w}");
    }
    if problems.is_empty() {
        println!(
            "ok: {} nodes, {} tour stops, {} hunks covered",
            map.nodes.len(),
            map.tour.len(),
            changes.units.len()
        );
        for line in changes.omitted() {
            println!("not in the map: {line}");
        }
    } else {
        eprintln!("{}: {} problem(s)", path.display(), problems.len());
        for p in &problems {
            eprintln!("  - {p}");
        }
        for line in changes.omitted() {
            eprintln!("not in the map: {line}");
        }
    }
    problems.is_empty()
}

/// Remove stale per-SHA store files, preserving the map's head and the selected map.
fn prune_store(store: &Path, keep_head: &str, keep_map: &Path) {
    const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);
    let Ok(entries) = std::fs::read_dir(store) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let keep_map = std::fs::canonicalize(keep_map).ok();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some((sha, _)) = name.to_str().and_then(|name| name.split_once('.')) else {
            continue;
        };
        if sha == keep_head
            || !matches!(sha.len(), 40 | 64)
            || !sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            continue;
        }
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let age = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok());
        if age.is_some_and(|age| age > MAX_AGE)
            && std::fs::canonicalize(entry.path()).ok() != keep_map
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub(crate) fn is_numbered(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

pub fn is_sha(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// A full sha that git resolves to itself.
pub(crate) fn is_commit(git: &Git, sha: &str) -> bool {
    is_sha(sha) && git.rev(sha).ok().as_deref() == Some(sha)
}

/// Consecutive runs in sorted line numbers: `[1, 2, 5]` → `[(1, 2), (5, 5)]`.
fn runs(lines: &[u32]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &l in lines {
        match out.last_mut() {
            Some(last) if last.1 + 1 == l => last.1 = l,
            _ => out.push((l, l)),
        }
    }
    out
}

fn duplicates<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = HashSet::new();
    ids.filter(|id| !seen.insert(*id)).collect()
}

fn node_names<'a>(
    node: &'a Node,
    owned: &'a HashMap<&str, Vec<&Unit>>,
) -> impl Iterator<Item = &'a str> {
    let symbol = node
        .symbol
        .trim()
        .trim_end_matches('/')
        .rsplit(['.', '/'])
        .next()
        .and_then(|part| part.rsplit("::").next())
        .filter(|s| !s.is_empty());
    owned
        .get(node.id.as_str())
        .into_iter()
        .flatten()
        .filter_map(|u| u.ident.as_deref())
        .chain(symbol)
}

/// Edges whose every recorded reference (`at`) is a property, a key or a local binding: none
/// of them can name the target node's code, so the arrow is likely a name match.
pub fn weak_edges(map: &ChangeMap, read_head: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let site = |a: &str| -> Option<(String, usize)> {
        let (file, line) = a.rsplit_once(':')?;
        Some((file.to_owned(), line.parse().ok()?))
    };
    let edges: Vec<_> = map
        .edges
        .iter()
        .filter(|e| !e.at.is_empty())
        .filter_map(|e| Some((e, map.nodes.iter().find(|n| n.id == e.to)?)))
        .collect();
    let files: BTreeSet<String> = edges
        .iter()
        .flat_map(|(e, target)| {
            e.at.iter()
                .filter_map(|a| site(a).map(|s| s.0))
                .chain(target.sites.iter().map(|s| s.file.clone()))
        })
        .collect();
    let parsed: HashMap<String, Parsed> = files
        .into_iter()
        .filter_map(|f| {
            let p = symbols::parse(&f, &read_head(&f)?).ok().flatten()?;
            Some((f, p))
        })
        .collect();
    let mut out = Vec::new();
    for (e, target) in edges {
        let sites: Vec<(String, usize)> = e.at.iter().filter_map(|a| site(a)).collect();
        // The target's declarations: (name, whether it is a method).
        let declared: HashMap<&str, bool> = target
            .sites
            .iter()
            .filter_map(|s| Some((s, parsed.get(&s.file)?)))
            .flat_map(|(s, p)| {
                p.symbols
                    .iter()
                    .filter(|d| d.start <= s.end as usize && s.start as usize <= d.end)
            })
            .map(|d| {
                (
                    d.ident.as_str(),
                    crate::scope::container(&d.name, &d.ident).is_some(),
                )
            })
            .collect();
        if declared.is_empty() {
            continue;
        }
        let names = |p: &Parsed, r: &symbols::Ident| match &r.role {
            Role::Key => false,
            Role::Name | Role::Type => !p.shadowed(r),
            Role::Package => true,
            Role::Member(q) => declared[r.name.as_str()] || p.namespaces.contains(q),
        };
        let strong = sites.iter().any(|(file, line)| {
            parsed.get(file).is_some_and(|p| {
                p.identifiers.iter().any(|r| {
                    r.line == *line && declared.contains_key(r.name.as_str()) && names(p, r)
                })
            })
        });
        if !strong && sites.len() == e.at.len() {
            out.push(format!(
                "edge {}->{}: no reference at {} names {}'s code (a property, key or local of the same name?)",
                e.from,
                e.to,
                e.at.join(", "),
                e.to
            ));
        }
    }
    out
}

type OwnedUnits<'a> = HashMap<&'a str, Vec<&'a Unit>>;

fn site_coverage<'a>(map: &'a ChangeMap, changes: &'a Changes) -> (OwnedUnits<'a>, Vec<String>) {
    let mut problems = Vec::new();
    let mut sites_by_file: HashMap<&str, Vec<(&str, u32, u32)>> = HashMap::new();
    for n in &map.nodes {
        for s in &n.sites {
            sites_by_file
                .entry(&s.file)
                .or_default()
                .push((&n.id, s.start, s.end));
        }
    }
    // Coverage, per line: every added head line of a non-test unit (or the anchor of a
    // deletion-only unit) lies in exactly one node's sites.
    let mut owned = OwnedUnits::new();
    for u in &changes.units {
        let lines = if u.added.is_empty() {
            vec![u.start]
        } else {
            u.added.clone()
        };
        let mut uncovered: Vec<u32> = Vec::new();
        let mut twice: Vec<(u32, Vec<&str>)> = Vec::new();
        let mut unit_owners = HashSet::new();
        for line in lines {
            let mut seen = HashSet::new();
            let owners: Vec<&str> = sites_by_file
                .get(u.file.as_str())
                .into_iter()
                .flatten()
                .filter(|(_, a, b)| *a <= line && line <= *b)
                .map(|(id, _, _)| *id)
                .filter(|id| seen.insert(*id))
                .collect();
            match owners.as_slice() {
                [] => uncovered.push(line),
                [one] => {
                    if unit_owners.insert(*one) {
                        owned.entry(one).or_default().push(u);
                    }
                }
                _ => twice.push((line, owners)),
            }
        }
        for (a, b) in runs(&uncovered) {
            problems.push(format!(
                "not covered: {}:{a}-{b} ({}) belongs to no node",
                u.file, u.symbol
            ));
        }
        let twice_lines: Vec<u32> = twice.iter().map(|t| t.0).collect();
        for (a, b) in runs(&twice_lines) {
            let ids = twice
                .iter()
                .find(|t| t.0 == a)
                .map(|t| t.1.join(", "))
                .unwrap_or_default();
            problems.push(format!(
                "covered twice: {}:{a}-{b} ({}) is in {ids}",
                u.file, u.symbol
            ));
        }
    }
    (owned, problems)
}

/// Semantic checks. `read_head` reads a repo file at the map's head.
pub fn check(
    map: &ChangeMap,
    changes: &Changes,
    read_head: &dyn Fn(&str) -> Option<String>,
) -> (Vec<String>, Vec<String>) {
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    if map.version != 1 {
        problems.push(format!("version must be 1, got {}", map.version));
    }
    for (name, sha) in [("base", &map.base), ("head", &map.head)] {
        if !is_sha(sha) {
            problems.push(format!(
                "{name} must be a full 40-character sha, got {sha:?}"
            ));
        }
    }
    for id in duplicates(map.nodes.iter().map(|n| n.id.as_str())) {
        problems.push(format!("duplicate node id {id}"));
    }
    let node_ids: HashSet<&str> = map.nodes.iter().map(|n| n.id.as_str()).collect();

    // Sites: start and end are changed lines of one file.
    let mut units_by_file: HashMap<&str, Vec<&Unit>> = HashMap::new();
    for u in &changes.units {
        units_by_file.entry(&u.file).or_default().push(u);
    }
    let in_unit = |file: &str, line: u32| {
        units_by_file
            .get(file)
            .is_some_and(|units| units.iter().any(|u| u.contains(line)))
    };
    let lanes: BTreeSet<&str> = map.nodes.iter().map(|n| n.lane.as_str()).collect();
    if lanes.len() > MAX_LANES {
        problems.push(format!(
            "{} lanes ({}): merge them into at most {MAX_LANES}",
            lanes.len(),
            lanes.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    for n in &map.nodes {
        if !is_numbered(&n.id, "N") {
            problems.push(format!("node id {:?} must look like N1", n.id));
        }
        if n.symbol.trim().is_empty() {
            problems.push(format!("{}: symbol is empty", n.id));
        }
        if n.caption.trim().is_empty() {
            problems.push(format!("{}: caption is empty", n.id));
        }
        problems.extend(over(
            &format!("{}: caption", n.id),
            n.caption.chars().count(),
            CAPTION_CHARS,
            "characters",
        ));
        if n.lane.trim().is_empty() || n.lane.chars().count() > LANE_MAX {
            problems.push(format!(
                "{}: lane must be 1 to {LANE_MAX} characters, got {:?}",
                n.id, n.lane
            ));
        }
        if n.sites.is_empty() && n.deletions.is_empty() && n.renames.is_empty() {
            problems.push(format!(
                "{}: needs at least one site, deletion or rename",
                n.id
            ));
        }
        for r in n.renames.iter().filter(|r| !changes.renames.contains(r)) {
            problems.push(format!(
                "{}: rename {} -> {} is not a listed move in base...head",
                n.id, r.from, r.to
            ));
        }
        for d in n
            .deletions
            .iter()
            .filter(|d| !changes.deleted.contains(&d.file))
        {
            problems.push(format!(
                "{}: deletion {} is not a deleted non-test file in base...head",
                n.id, d.file
            ));
        }
        for s in &n.sites {
            let at = format!("{} site {}:{}-{}", n.id, s.file, s.start, s.end);
            if s.start > s.end {
                problems.push(format!("{at}: start is after end"));
            } else if !units_by_file.contains_key(s.file.as_str()) {
                problems.push(format!(
                    "{at}: file has no changed non-test hunk in base...head"
                ));
            } else if !in_unit(&s.file, s.start) || !in_unit(&s.file, s.end) {
                problems.push(format!(
                    "{at}: start or end is not a changed line of any hunk"
                ));
            }
        }
    }

    let (owned, coverage_problems) = site_coverage(map, changes);
    problems.extend(coverage_problems);
    let mut check_owners = |subject: std::fmt::Arguments<'_>, owners: &[&str]| match owners {
        [] => problems.push(format!("not covered: {subject} belongs to no node")),
        [_] => {}
        many => problems.push(format!(
            "covered twice: {subject} is in {}",
            many.join(", ")
        )),
    };
    for r in &changes.renames {
        let owners: Vec<&str> = map
            .nodes
            .iter()
            .filter(|n| n.renames.contains(r))
            .map(|n| n.id.as_str())
            .collect();
        check_owners(format_args!("move {} -> {}", r.from, r.to), &owners);
    }
    for file in &changes.deleted {
        let owners: Vec<&str> = map
            .nodes
            .iter()
            .filter(|n| n.deletions.iter().any(|d| &d.file == file))
            .map(|n| n.id.as_str())
            .collect();
        check_owners(format_args!("deleted file {file}"), &owners);
    }

    for id in map.tour.iter().filter(|id| !node_ids.contains(id.as_str())) {
        problems.push(format!("tour: unknown node {id}"));
    }
    for id in duplicates(map.tour.iter().map(String::as_str)) {
        problems.push(format!("tour: {id} appears twice"));
    }
    for n in map.nodes.iter().filter(|n| !map.tour.contains(&n.id)) {
        problems.push(format!("tour: {} is missing", n.id));
    }
    for e in &map.edges {
        let edge = format!("edge {}->{}", e.from, e.to);
        for end in [&e.from, &e.to]
            .into_iter()
            .filter(|id| !node_ids.contains(id.as_str()))
        {
            problems.push(format!("{edge}: unknown node {end}"));
        }
        if e.at.is_empty() {
            problems.push(format!("{edge}: needs at least one at line"));
            continue;
        }
        let target = map.nodes.iter().find(|n| n.id == e.to);
        let target_names: BTreeSet<_> = target
            .into_iter()
            .flat_map(|n| node_names(n, &owned))
            .collect();
        let mut names_target = false;
        for at in &e.at {
            let names_on_line = (|| {
                let (file, line) = at.rsplit_once(':')?;
                if file.is_empty() || !line.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let index = line.parse::<usize>().ok()?.checked_sub(1)?;
                let source = read_head(file)?;
                let line = source.lines().nth(index)?;
                Some(
                    target_names
                        .iter()
                        .any(|name| facts::contains_word(line, name)),
                )
            })();
            if let Some(found) = names_on_line {
                names_target |= found;
            } else {
                problems.push(format!(
                    "{edge}: at {at:?} must be a path:line that exists at head"
                ));
            }
        }
        if !names_target && let Some(target) = target {
            let names = target_names.into_iter().collect::<Vec<_>>().join(", ");
            let names = if names.is_empty() {
                &target.symbol
            } else {
                &names
            };
            warnings.push(format!("{edge}: no at line names {names}"));
        }
    }

    (problems, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::{Deletion, Node, Rename, Site};

    #[test]
    fn store_pruning_preserves_recent_and_non_sha_files() {
        let repo = crate::testutil::TempRepo::new("prune-store");
        let store = repo.path().join("store");
        std::fs::create_dir(&store).expect("create store");
        let keep_head = "a".repeat(40);
        let old = format!("{}.facts.json", "b".repeat(40));
        let fresh = format!("{}.json", "c".repeat(64));
        let kept = format!("{keep_head}.review.md");
        let map = format!("{}.json", "d".repeat(40));
        let old_time =
            std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 24 * 60 * 60);
        for name in [&old, &fresh, "codebase.md", &kept, &map, "notes.txt"] {
            let path = store.join(name);
            std::fs::write(&path, "test").expect("write store file");
            if name != fresh {
                std::fs::File::options()
                    .write(true)
                    .open(&path)
                    .expect("open store file")
                    .set_modified(old_time)
                    .expect("set old mtime");
            }
        }
        prune_store(&store, &keep_head, &store.join(&map));
        assert!(!store.join(old).exists());
        for name in [&fresh, "codebase.md", &kept, &map, "notes.txt"] {
            assert!(store.join(name).exists(), "{name} should be kept");
        }
    }

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn unit(file: &str, start: u32, end: u32, ident: &str) -> Unit {
        Unit {
            file: file.into(),
            start,
            end,
            symbol: ident.into(),
            ident: Some(ident.into()),
            added: (start..=end).collect(),
        }
    }

    fn node(id: &str, sites: &[(&str, u32, u32)]) -> Node {
        Node {
            id: id.into(),
            symbol: id.into(),
            lane: "services".into(),
            caption: "does a thing".into(),
            sites: sites
                .iter()
                .map(|&(file, start, end)| Site {
                    file: file.into(),
                    start,
                    end,
                })
                .collect(),
            ..Node::default()
        }
    }

    /// Two hunks of `fee` in `a.ts` (lines 10-12 and 20) and one hunk of `note` in `b.ts`.
    fn fixture() -> (ChangeMap, Changes) {
        let changes = Changes {
            units: vec![
                unit("a.ts", 10, 12, "fee"),
                unit("a.ts", 20, 20, "fee"),
                unit("b.ts", 5, 6, "note"),
            ],
            ..Changes::default()
        };
        let map = ChangeMap {
            version: 1,
            path: None,
            base: SHA.into(),
            head: SHA.into(),
            nodes: vec![
                node("N1", &[("a.ts", 10, 12), ("a.ts", 20, 20)]),
                node("N2", &[("b.ts", 5, 6)]),
            ],
            edges: Vec::new(),
            tour: vec!["N1".into(), "N2".into()],
        };
        (map, changes)
    }

    fn problems(map: &ChangeMap, changes: &Changes) -> Vec<String> {
        check(map, changes, &|_| None).0
    }

    #[test]
    fn valid_map_has_no_problems() {
        let (map, changes) = fixture();
        assert_eq!(problems(&map, &changes), Vec::<String>::new());
    }

    #[test]
    fn a_caption_is_one_line_of_read_order() {
        let (mut map, changes) = fixture();
        map.nodes[0].caption = "é".repeat(120);
        assert_eq!(problems(&map, &changes), Vec::<String>::new());
        map.nodes[0].caption.push('x');
        assert_eq!(
            problems(&map, &changes),
            ["N1: caption has 121 characters, the limit is 120"]
        );
    }

    #[test]
    fn site_outside_any_hunk_fails() {
        let (mut map, changes) = fixture();
        map.nodes[0].sites.push(Site {
            file: "a.ts".into(),
            start: 14,
            end: 15,
        });
        let got = problems(&map, &changes);
        assert_eq!(
            got,
            vec!["N1 site a.ts:14-15: start or end is not a changed line of any hunk"]
        );
    }

    #[test]
    fn site_in_unchanged_file_fails() {
        let (mut map, changes) = fixture();
        map.nodes[1].sites.push(Site {
            file: "c.ts".into(),
            start: 1,
            end: 1,
        });
        assert!(problems(&map, &changes)[0].contains("file has no changed non-test hunk"));
    }

    #[test]
    fn uncovered_hunk_fails() {
        let (mut map, changes) = fixture();
        map.nodes[0].sites.pop();
        assert_eq!(
            problems(&map, &changes),
            vec!["not covered: a.ts:20-20 (fee) belongs to no node"]
        );
    }

    #[test]
    fn hunk_in_two_nodes_fails() {
        let (mut map, changes) = fixture();
        map.nodes[1].sites.push(Site {
            file: "a.ts".into(),
            start: 20,
            end: 20,
        });
        assert!(
            problems(&map, &changes)
                .iter()
                .any(|p| p == "covered twice: a.ts:20-20 (fee) is in N1, N2")
        );
    }

    #[test]
    fn tour_must_list_every_known_node_once() {
        let (mut map, changes) = fixture();
        map.tour = vec!["N1".into(), "N1".into(), "N9".into()];
        let got = problems(&map, &changes);
        assert_eq!(
            got,
            vec![
                "tour: unknown node N9",
                "tour: N1 appears twice",
                "tour: N2 is missing"
            ]
        );
    }

    #[test]
    fn edges_whose_references_name_nothing_warn() {
        let (mut map, _) = fixture();
        map.nodes = vec![
            node("N1", &[("web.ts", 3, 7)]),
            node("N2", &[("db.ts", 1, 1)]),
        ];
        let web = "import { api } from '~/api'\nimport * as db from '~/db'\nexport const a = () => api.referral.get()\nexport const b = (referral: R) => referral\nexport const c = () => ({ referral: 1 })\nexport const d = () => db.referral\nexport const e = () => referral\n";
        let read_head = |f: &str| match f {
            "web.ts" => Some(web.to_owned()),
            "db.ts" => Some("export const referral = 1\n".to_owned()),
            _ => None,
        };
        let mut warned = |at: &[&str]| {
            map.edges = vec![crate::map::Edge {
                from: "N1".into(),
                to: "N2".into(),
                kind: crate::map::EdgeKind::Calls,
                at: at.iter().map(|&a| a.to_owned()).collect(),
            }];
            !weak_edges(&map, &read_head).is_empty()
        };
        assert!(warned(&["web.ts:3", "web.ts:4", "web.ts:5"]));
        assert!(!warned(&["web.ts:3", "web.ts:6"]), "a namespace member");
        assert!(!warned(&["web.ts:7"]), "a plain name");
        assert!(!warned(&[]), "no references recorded");
    }

    #[test]
    fn edges_require_head_lines_and_warn_when_the_target_is_unnamed() {
        let (mut map, changes) = fixture();
        map.nodes[1].symbol = "app/db::save".into();
        for (at, want_problems, want_warnings) in [
            (
                vec![],
                vec!["edge N1->N2: needs at least one at line"],
                vec![],
            ),
            (
                vec!["a.test.ts:99", "a.test.ts:2"],
                vec!["edge N1->N2: at \"a.test.ts:99\" must be a path:line that exists at head"],
                vec![],
            ),
            (
                vec!["a.test.ts:1"],
                vec![],
                vec!["edge N1->N2: no at line names note, save"],
            ),
            (vec!["a.test.ts:3"], vec![], vec![]),
            (vec!["a.test.ts:2"], vec![], vec![]),
        ] {
            map.edges = vec![crate::map::Edge {
                from: "N1".into(),
                to: "N2".into(),
                kind: crate::map::EdgeKind::Calls,
                at: at.into_iter().map(str::to_owned).collect(),
            }];
            let read_head = |file: &str| {
                (file == "a.test.ts")
                    .then(|| "fee()\n  test('charges the fee', () => save())\nnote()".into())
            };
            assert_eq!(
                check(&map, &changes, &read_head),
                (
                    want_problems.into_iter().map(str::to_owned).collect(),
                    want_warnings.into_iter().map(str::to_owned).collect()
                )
            );
        }
    }

    #[test]
    fn unknown_edge_ends_fail() {
        let (mut map, changes) = fixture();
        map.edges.push(crate::map::Edge {
            from: "N1".into(),
            to: "N5".into(),
            kind: crate::map::EdgeKind::Calls,
            at: Vec::new(),
        });
        let got = problems(&map, &changes);
        assert_eq!(
            got,
            vec![
                "edge N1->N5: unknown node N5",
                "edge N1->N5: needs at least one at line"
            ]
        );
    }

    #[test]
    fn lanes_must_be_short_and_few() {
        let (mut map, changes) = fixture();
        map.nodes[0].lane = " ".into();
        assert_eq!(
            problems(&map, &changes),
            vec!["N1: lane must be 1 to 24 characters, got \" \""]
        );
        map.nodes[0].lane = "the billing and invoicing part".into();
        assert_eq!(
            problems(&map, &changes),
            vec!["N1: lane must be 1 to 24 characters, got \"the billing and invoicing part\""]
        );
        map.nodes[0].lane = "services".into();
        map.nodes[1].lane = "notes".into();
        let mut changes = changes;
        for k in 3..=6 {
            let line = k * 10;
            changes.units.push(unit("c.ts", line, line, "c"));
            let id = format!("N{k}");
            let mut n = node(&id, &[("c.ts", line, line)]);
            n.lane = format!("lane{k}");
            map.nodes.push(n);
            map.tour.push(id);
        }
        assert_eq!(
            problems(&map, &changes),
            vec![
                "6 lanes (lane3, lane4, lane5, lane6, notes, services): merge them into at most 5"
            ]
        );
    }

    #[test]
    fn ids_and_shas_are_checked() {
        let (mut map, changes) = fixture();
        map.base = "abc".into();
        map.nodes[0].id = "X1".into();
        map.tour[0] = "X1".into();
        let got = problems(&map, &changes);
        assert!(
            got.iter().any(|p| p.starts_with("base must be a full")),
            "{got:?}"
        );
        assert!(
            got.iter().any(|p| p.starts_with("node id \"X1\"")),
            "{got:?}"
        );
    }

    #[test]
    fn a_node_needs_a_symbol() {
        let (mut map, changes) = fixture();
        map.nodes[0].symbol = " ".into();
        assert_eq!(problems(&map, &changes), vec!["N1: symbol is empty"]);
    }

    #[test]
    fn a_change_to_tests_only_maps_to_no_nodes() {
        let (mut map, mut changes) = fixture();
        changes.units.clear();
        map.nodes.clear();
        map.tour.clear();
        assert_eq!(problems(&map, &changes), Vec::<String>::new());
    }

    #[test]
    fn coverage_is_per_changed_line() {
        let (mut map, changes) = fixture();
        map.nodes[0].sites[0].end = 10;
        assert_eq!(
            problems(&map, &changes),
            vec!["not covered: a.ts:11-12 (fee) belongs to no node"],
            "a site touching one line of a hunk does not cover the rest"
        );
    }

    #[test]
    fn deleted_files_need_exactly_one_node() {
        let (mut map, mut changes) = fixture();
        changes.deleted = vec!["old.ts".into()];
        assert_eq!(
            problems(&map, &changes),
            vec!["not covered: deleted file old.ts belongs to no node"]
        );
        let mut gone = node("N3", &[]);
        gone.deletions = vec![Deletion {
            file: "old.ts".into(),
        }];
        map.nodes.push(gone.clone());
        map.tour.push("N3".into());
        assert_eq!(problems(&map, &changes), Vec::<String>::new());
        map.nodes[1].deletions = vec![Deletion {
            file: "old.ts".into(),
        }];
        assert_eq!(
            problems(&map, &changes),
            vec!["covered twice: deleted file old.ts is in N2, N3"]
        );
        map.nodes[1].deletions = vec![Deletion {
            file: "kept.ts".into(),
        }];
        assert_eq!(
            problems(&map, &changes),
            vec!["N2: deletion kept.ts is not a deleted non-test file in base...head"]
        );
    }

    #[test]
    fn moves_need_exactly_one_node() {
        let (mut map, mut changes) = fixture();
        let mv = Rename {
            from: "a.ts".into(),
            to: "b.ts".into(),
        };
        changes.renames = vec![mv.clone()];
        assert_eq!(
            problems(&map, &changes),
            vec!["not covered: move a.ts -> b.ts belongs to no node"]
        );
        map.nodes[1].renames = vec![mv.clone()];
        assert_eq!(problems(&map, &changes), Vec::<String>::new());
        map.nodes[0].renames = vec![mv];
        assert_eq!(
            problems(&map, &changes),
            vec!["covered twice: move a.ts -> b.ts is in N1, N2"]
        );
    }

    #[test]
    fn option_like_shas_never_reach_git() {
        let repo = crate::testutil::TempRepo::new("evil");
        repo.write("a.ts", "const a = 1\n");
        let head = repo.commit("base");
        let target = repo.path().join("pwned");
        for (base, head) in [
            (format!("--output={}", target.display()), head.clone()),
            (head.clone(), format!("--output={}", target.display())),
        ] {
            let map = format!(
                r#"{{"version":1,"base":"{base}","head":"{head}","nodes":[],"edges":[],"tour":[]}}"#
            );
            let path = repo.path().join("evil.json");
            std::fs::write(&path, map).expect("write map");
            let rules = Rules::load(None).expect("rules");
            let valid = run(&Git::new(repo.path()), &rules, &path)
                .expect("rejected as a problem, not a git error");
            assert!(!valid, "an option-like sha must be rejected");
            assert!(!target.exists(), "git must not write {}", target.display());
        }
    }
}
