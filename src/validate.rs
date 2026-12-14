//! `overview-me validate`: the map must agree with git.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::facts::{self, Changes, Unit};
use crate::git::Git;
use crate::map::{ChangeMap, Node, Status, TestRef};
use crate::rules::{LANE_MAX, MAX_LANES, Rules};
use crate::symbols::{self, Parsed, Role};

/// Reads, deserializes and checks a map. Prints every problem; returns whether it is valid.
///
/// # Errors
/// When the file cannot be read or git fails. Schema and semantic problems are not errors.
pub fn run(git: &Git, rules: &Rules, path: &Path) -> Result<bool> {
    Ok(load(git, rules, path)?
        .is_some_and(|(map, changes)| check_loaded(git, rules, path, &map, &changes)))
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

fn check_loaded(git: &Git, rules: &Rules, path: &Path, map: &ChangeMap, changes: &Changes) -> bool {
    let exported = changes.exported();
    let tested = facts::tested_names(git, &map.head, &changes.test_files, &exported);
    let read_spec = |p: &Path| std::fs::read_to_string(p).ok();
    let read_head = |file: &str| git.show(&map.head, file);
    // Inline Rust test modules live in ordinary .rs files.
    let is_test_file = |file: &str| rules.is_test(file) || symbols::holds_inline_tests(file);
    let (problems, warnings) = check(map, changes, &tested, &read_spec, &read_head, &is_test_file);
    for w in warnings.into_iter().chain(weak_edges(map, &read_head)) {
        eprintln!("warning: {w}");
    }
    if problems.is_empty() {
        println!(
            "ok: {} nodes, {} tour stops, {} criteria, {} hunks covered",
            map.nodes.len(),
            map.tour.len(),
            map.criteria.len(),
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

/// Callouts lose their signal when there are many.
const MAX_CALLOUTS: usize = 5;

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
    include_symbol: bool,
) -> impl Iterator<Item = &'a str> {
    let symbol = node
        .symbol
        .trim()
        .trim_end_matches('/')
        .rsplit(['.', '/'])
        .next()
        .and_then(|part| part.rsplit("::").next())
        .filter(|s| include_symbol && !s.is_empty());
    owned
        .get(node.id.as_str())
        .into_iter()
        .flatten()
        .filter_map(|u| u.ident.as_deref())
        .chain(symbol)
}

/// GitHub-style heading anchor: lowercase, spaces to `-`, other punctuation dropped.
pub fn slug(heading: &str) -> String {
    heading
        .trim()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' => Some('-'),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn heading_slugs(markdown: &str) -> HashSet<String> {
    markdown
        .lines()
        .filter_map(|l| {
            let rest = l.trim_start_matches('#');
            (rest.len() < l.len() && l.len() - rest.len() <= 6 && rest.starts_with(' '))
                .then(|| slug(rest))
        })
        .collect()
}

fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(path),
    }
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

pub(crate) fn site_coverage<'a>(
    map: &'a ChangeMap,
    changes: &'a Changes,
) -> (OwnedUnits<'a>, Vec<String>) {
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

pub(crate) type TestFiles<'a> = HashMap<&'a str, Option<Result<(String, Vec<TestRef>)>>>;

/// Check each citation and return the linked names when proof is indirect.
pub(crate) fn check_criterion_tests<'a>(
    tests: &'a [TestRef],
    linked: &[&Node],
    owned: &OwnedUnits<'_>,
    test_decls: &mut TestFiles<'a>,
    read_head: &dyn Fn(&str) -> Option<String>,
    is_test_file: &dyn Fn(&str) -> bool,
) -> Vec<Result<Option<String>, String>> {
    let linked_names: BTreeSet<_> = linked
        .iter()
        .flat_map(|n| {
            let has_code = n.sites.iter().any(|s| symbols::is_code(&s.file))
                || n.deletions.iter().any(|d| symbols::is_code(&d.file))
                || n.renames.iter().any(|r| symbols::is_code(&r.to));
            node_names(n, owned, has_code)
        })
        .collect();
    tests
        .iter()
        .map(|t| {
            if !is_test_file(&t.file) {
                return Err("not a test file".into());
            }
            // Only a file that was read is cached: a failed read is retried for the next test.
            if !matches!(test_decls.get(t.file.as_str()), Some(Some(_))) {
                let read = read_head(&t.file)
                    .map(|src| facts::declarations_in(&src, &t.file).map(|decls| (src, decls)));
                test_decls.insert(t.file.as_str(), read);
            }
            let (src, decls) = test_decls[t.file.as_str()]
                .as_ref()
                .ok_or("file not found at head")?
                .as_ref()
                .map_err(|err| format!("cannot parse: {err}"))?;
            // Several tests can share a line; any of them may be the one meant.
            let here: Vec<&str> = decls
                .iter()
                .filter(|d| d.line == t.line)
                .map(|d| d.name.as_str())
                .collect();
            if here.is_empty() {
                return Err(
                    "no test declaration (test(, it(, describe( or #[test]) on that line".into(),
                );
            }
            if !here.contains(&t.name.as_str()) {
                let names: Vec<String> = here.iter().map(|n| format!("{n:?}")).collect();
                return Err(format!(
                    "the test there is named {}, not {:?}",
                    names.join(" or "),
                    t.name
                ));
            }
            if linked_names.is_empty() {
                return Ok(None);
            }
            let start = t.line as usize - 1;
            let end = decls.iter().map(|d| d.line).filter(|&l| l > t.line).min();
            let mut body = src
                .lines()
                .skip(start)
                .take(end.map_or(usize::MAX, |l| (l - t.line) as usize));
            let names_linked_code = body.any(|line| {
                linked_names
                    .iter()
                    .any(|name| facts::contains_word(line, name))
            });
            Ok((!names_linked_code)
                .then(|| linked_names.iter().copied().collect::<Vec<_>>().join(", ")))
        })
        .collect()
}

/// Semantic checks. `tested` holds the exported names that changed test files reference;
/// `read_spec` reads a spec file and `read_head` a repo file at the map's head.
pub fn check(
    map: &ChangeMap,
    changes: &Changes,
    tested: &HashSet<String>,
    read_spec: &dyn Fn(&Path) -> Option<String>,
    read_head: &dyn Fn(&str) -> Option<String>,
    is_test_file: &dyn Fn(&str) -> bool,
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
    for id in duplicates(map.criteria.iter().map(|c| c.id.as_str())) {
        problems.push(format!("duplicate criterion id {id}"));
    }
    let node_ids: HashSet<&str> = map.nodes.iter().map(|n| n.id.as_str()).collect();
    let criterion_ids: HashSet<&str> = map.criteria.iter().map(|c| c.id.as_str()).collect();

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
    for n in &map.nodes {
        for c in n
            .criteria
            .iter()
            .filter(|c| !criterion_ids.contains(c.as_str()))
        {
            problems.push(format!("{}: unknown criterion {c}", n.id));
        }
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
            .flat_map(|n| node_names(n, &owned, true))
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

    // Callouts: few, each at a line inside its node's sites.
    if map.callouts.len() > MAX_CALLOUTS {
        problems.push(format!(
            "callouts: {} given, at most {MAX_CALLOUTS}",
            map.callouts.len()
        ));
    }
    for (i, c) in map.callouts.iter().enumerate() {
        let at = format!("callout {} ({} {}:{})", i + 1, c.node, c.file, c.line);
        if c.note.trim().is_empty() {
            problems.push(format!("{at}: note is empty"));
        }
        match map.nodes.iter().find(|n| n.id == c.node) {
            None => problems.push(format!("{at}: unknown node {}", c.node)),
            Some(n)
                if !n
                    .sites
                    .iter()
                    .any(|s| s.file == c.file && s.start <= c.line && c.line <= s.end) =>
            {
                problems.push(format!("{at}: line is not inside any site of {}", n.id));
            }
            Some(_) => {}
        }
    }

    // Tested flags are facts, and comment-only code proves nothing.
    for n in &map.nodes {
        let units = owned.get(n.id.as_str()).map_or(&[][..], Vec::as_slice);
        let want = units.iter().any(|u| u.tested(tested));
        if n.touched_by_test != want {
            problems.push(format!(
                "{}: touchedByTest must be {want} (from changed test files)",
                n.id
            ));
        }
        if !n.criteria.is_empty() && !units.is_empty() && units.iter().all(|u| u.comment_only) {
            problems.push(format!(
                "{}: only touches comments, so it must not link a criterion",
                n.id
            ));
        }
    }

    let mut test_decls = HashMap::new();
    for c in &map.criteria {
        if !is_numbered(&c.id, "REF-") {
            problems.push(format!("criterion id {:?} must look like REF-1", c.id));
        }
        if c.text.trim().is_empty() {
            problems.push(format!("{}: text is empty", c.id));
        }
        let linked: Vec<_> = map
            .nodes
            .iter()
            .filter(|n| n.criteria.contains(&c.id))
            .collect();
        for (t, result) in c.tests.iter().zip(check_criterion_tests(
            &c.tests,
            &linked,
            &owned,
            &mut test_decls,
            read_head,
            is_test_file,
        )) {
            let at = format!("{}: test {}:{}", c.id, t.file, t.line);
            match result {
                Err(problem) => problems.push(format!("{at}: {problem}")),
                Ok(Some(names)) => warnings.push(format!("{at} {} names none of {names}", t.name)),
                Ok(None) => {}
            }
        }
        match c.status {
            Status::Missing if !linked.is_empty() => {
                problems.push(format!(
                    "{}: status missing but {} link it",
                    c.id,
                    linked
                        .iter()
                        .map(|n| n.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            Status::Implemented if linked.is_empty() => {
                problems.push(format!("{}: status implemented but no node links it", c.id));
            }
            _ => {}
        }
        if let Some(spec_ref) = &c.spec_ref {
            match spec_ref.rsplit_once('#') {
                None => problems.push(format!(
                    "{}: specRef {spec_ref:?} must be file#heading-slug",
                    c.id
                )),
                Some((file, anchor)) => {
                    let path = expand_home(file);
                    match read_spec(&path) {
                        None => problems.push(format!(
                            "{}: specRef file not found: {}",
                            c.id,
                            path.display()
                        )),
                        Some(md) if !heading_slugs(&md).contains(anchor) => {
                            let mut known: Vec<String> = heading_slugs(&md).into_iter().collect();
                            known.sort();
                            problems.push(format!(
                                "{}: specRef heading #{anchor} not in {} (headings: {})",
                                c.id,
                                path.display(),
                                known.join(", ")
                            ));
                        }
                        Some(_) => {}
                    }
                }
            }
        }
    }
    (problems, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::{Callout, CalloutTag, Criterion, Deletion, Node, Rename, Site, TestRef};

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
    const SPEC: &str = "# Spec\n\n## 01 The offer\n\ntext\n";
    const TEST_FILE: &str = "describe('fee', () => {\n  test('charges the fee', () => {})\n})\ntest('first', () => fee()); test('second', () => {})\n";

    fn unit(file: &str, start: u32, end: u32, ident: &str, comment_only: bool) -> Unit {
        Unit {
            file: file.into(),
            start,
            end,
            symbol: ident.into(),
            ident: Some(ident.into()),
            exported: true,
            comment_only,
            added: (start..=end).collect(),
        }
    }

    fn node(
        id: &str,
        criteria: &[&str],
        touched_by_test: bool,
        sites: &[(&str, u32, u32)],
    ) -> Node {
        Node {
            id: id.into(),
            symbol: id.into(),
            lane: "services".into(),
            caption: "does a thing".into(),
            criteria: criteria.iter().map(|&c| c.into()).collect(),
            touched_by_test,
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

    /// Two hunks in `a.ts` (lines 10-12, `fee` is tested) and one comment-only hunk in `b.ts`.
    fn fixture() -> (ChangeMap, Changes, HashSet<String>) {
        let changes = Changes {
            units: vec![
                unit("a.ts", 10, 12, "fee", false),
                unit("a.ts", 20, 20, "fee", false),
                unit("b.ts", 5, 6, "note", true),
            ],
            ..Changes::default()
        };
        let map = ChangeMap {
            version: 1,
            path: None,
            base: SHA.into(),
            head: SHA.into(),
            spec: Some("/spec.md".into()),
            criteria: vec![Criterion {
                id: "REF-1".into(),
                text: "charges the fee".into(),
                spec_ref: Some("/spec.md#01-the-offer".into()),
                status: Status::Implemented,
                tests: vec![TestRef {
                    file: "a.test.ts".into(),
                    line: 2,
                    name: "charges the fee".into(),
                }],
            }],
            nodes: vec![
                node(
                    "N1",
                    &["REF-1"],
                    true,
                    &[("a.ts", 10, 12), ("a.ts", 20, 20)],
                ),
                node("N2", &[], false, &[("b.ts", 5, 6)]),
            ],
            edges: Vec::new(),
            tour: vec!["N1".into(), "N2".into()],
            callouts: vec![Callout {
                tag: CalloutTag::Subtle,
                node: "N1".into(),
                file: "a.ts".into(),
                line: 10,
                note: "the fee now rounds down".into(),
            }],
        };
        (map, changes, HashSet::from(["fee".to_owned()]))
    }

    fn problems(map: &ChangeMap, changes: &Changes, tested: &HashSet<String>) -> Vec<String> {
        let read_spec = |p: &Path| (p == Path::new("/spec.md")).then(|| SPEC.to_owned());
        let read_head = |f: &str| (f == "a.test.ts").then(|| TEST_FILE.to_owned());
        let is_test_file = |f: &str| f.ends_with(".test.ts");
        check(map, changes, tested, &read_spec, &read_head, &is_test_file).0
    }

    #[test]
    fn valid_map_has_no_problems() {
        let (map, changes, tested) = fixture();
        assert_eq!(problems(&map, &changes, &tested), Vec::<String>::new());
    }

    #[test]
    fn site_outside_any_hunk_fails() {
        let (mut map, changes, tested) = fixture();
        map.nodes[0].sites.push(Site {
            file: "a.ts".into(),
            start: 14,
            end: 15,
        });
        let got = problems(&map, &changes, &tested);
        assert_eq!(
            got,
            vec!["N1 site a.ts:14-15: start or end is not a changed line of any hunk"]
        );
    }

    #[test]
    fn site_in_unchanged_file_fails() {
        let (mut map, changes, tested) = fixture();
        map.nodes[1].sites.push(Site {
            file: "c.ts".into(),
            start: 1,
            end: 1,
        });
        assert!(problems(&map, &changes, &tested)[0].contains("file has no changed non-test hunk"));
    }

    #[test]
    fn uncovered_hunk_fails() {
        let (mut map, changes, tested) = fixture();
        map.nodes[0].sites.pop();
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["not covered: a.ts:20-20 (fee) belongs to no node"]
        );
    }

    #[test]
    fn hunk_in_two_nodes_fails() {
        let (mut map, changes, tested) = fixture();
        map.nodes[1].sites.push(Site {
            file: "a.ts".into(),
            start: 20,
            end: 20,
        });
        assert!(
            problems(&map, &changes, &tested)
                .iter()
                .any(|p| p == "covered twice: a.ts:20-20 (fee) is in N1, N2")
        );
    }

    #[test]
    fn tour_must_list_every_known_node_once() {
        let (mut map, changes, tested) = fixture();
        map.tour = vec!["N1".into(), "N1".into(), "N9".into()];
        let got = problems(&map, &changes, &tested);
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
        let (mut map, _, _) = fixture();
        map.nodes = vec![
            node("N1", &[], false, &[("web.ts", 3, 7)]),
            node("N2", &[], false, &[("db.ts", 1, 1)]),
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
        let (mut map, changes, tested) = fixture();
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
                check(
                    &map,
                    &changes,
                    &tested,
                    &|_| Some(SPEC.into()),
                    &read_head,
                    &|_| true
                ),
                (
                    want_problems.into_iter().map(str::to_owned).collect(),
                    want_warnings.into_iter().map(str::to_owned).collect()
                )
            );
        }
    }

    #[test]
    fn unknown_criterion_and_edge_ends_fail() {
        let (mut map, changes, tested) = fixture();
        map.nodes[0].criteria.push("REF-7".into());
        map.edges.push(crate::map::Edge {
            from: "N1".into(),
            to: "N5".into(),
            kind: crate::map::EdgeKind::Calls,
            at: Vec::new(),
        });
        let got = problems(&map, &changes, &tested);
        assert_eq!(
            got,
            vec![
                "N1: unknown criterion REF-7",
                "edge N1->N5: unknown node N5",
                "edge N1->N5: needs at least one at line"
            ]
        );
    }

    #[test]
    fn lanes_must_be_short_and_few() {
        let (mut map, changes, tested) = fixture();
        map.nodes[0].lane = " ".into();
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["N1: lane must be 1 to 24 characters, got \" \""]
        );
        map.nodes[0].lane = "the billing and invoicing part".into();
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["N1: lane must be 1 to 24 characters, got \"the billing and invoicing part\""]
        );
        map.nodes[0].lane = "services".into();
        map.nodes[1].lane = "notes".into();
        let mut changes = changes;
        for k in 3..=6 {
            let line = k * 10;
            changes.units.push(unit("c.ts", line, line, "c", false));
            let id = format!("N{k}");
            let mut n = node(&id, &[], false, &[("c.ts", line, line)]);
            n.lane = format!("lane{k}");
            map.nodes.push(n);
            map.tour.push(id);
        }
        assert_eq!(
            problems(&map, &changes, &tested),
            vec![
                "6 lanes (lane3, lane4, lane5, lane6, notes, services): merge them into at most 5"
            ]
        );
    }

    #[test]
    fn callouts_must_point_into_their_node() {
        let (mut map, changes, tested) = fixture();
        let base = map.callouts[0].clone();
        let cases = [
            (
                Callout {
                    node: "N9".into(),
                    ..base.clone()
                },
                "callout 1 (N9 a.ts:10): unknown node N9",
            ),
            (
                Callout {
                    node: "N2".into(),
                    ..base.clone()
                },
                "callout 1 (N2 a.ts:10): line is not inside any site of N2",
            ),
            (
                Callout {
                    line: 15,
                    ..base.clone()
                },
                "callout 1 (N1 a.ts:15): line is not inside any site of N1",
            ),
            (
                Callout {
                    note: " ".into(),
                    ..base.clone()
                },
                "callout 1 (N1 a.ts:10): note is empty",
            ),
        ];
        for (c, want) in cases {
            map.callouts = vec![c];
            assert_eq!(problems(&map, &changes, &tested), vec![want]);
        }
        map.callouts = vec![base; 6];
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["callouts: 6 given, at most 5"]
        );
        map.callouts.clear();
        assert_eq!(problems(&map, &changes, &tested), Vec::<String>::new());
    }

    #[test]
    fn maps_without_callouts_still_load() {
        let json = format!(
            r#"{{"version":1,"base":"{SHA}","head":"{SHA}","criteria":[],"nodes":[],"edges":[],"tour":[]}}"#
        );
        let map: ChangeMap = serde_json::from_str(&json).expect("callouts are optional");
        assert!(map.callouts.is_empty());
    }

    #[test]
    fn bad_spec_ref_heading_fails() {
        let (mut map, changes, tested) = fixture();
        map.criteria[0].spec_ref = Some("/spec.md#09-nowhere".into());
        let got = problems(&map, &changes, &tested);
        assert_eq!(
            got,
            vec![
                "REF-1: specRef heading #09-nowhere not in /spec.md (headings: 01-the-offer, spec)"
            ]
        );
    }

    #[test]
    fn missing_spec_file_fails() {
        let (mut map, changes, tested) = fixture();
        map.criteria[0].spec_ref = Some("/nope.md#01-the-offer".into());
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["REF-1: specRef file not found: /nope.md"]
        );
    }

    #[test]
    fn touched_by_test_must_match_the_facts() {
        let (mut map, changes, tested) = fixture();
        map.nodes[0].touched_by_test = false;
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["N1: touchedByTest must be true (from changed test files)"]
        );
    }

    #[test]
    fn criterion_tests_must_be_real_test_declarations() {
        let (mut map, changes, tested) = fixture();
        let bad = [
            ("a.test.ts", 1, "fee", ""),
            ("a.test.ts", 3, "charges the fee", "no test declaration"),
            (
                "a.test.ts",
                2,
                "other name",
                "is named \"charges the fee\", not \"other name\"",
            ),
            (
                "gone.test.ts",
                2,
                "charges the fee",
                "file not found at head",
            ),
            ("a.test.ts", 99, "charges the fee", "no test declaration"),
            ("a.ts", 10, "fee", "not a test file"),
        ];
        for (file, line, name, want) in bad {
            map.criteria[0].tests = vec![TestRef {
                file: file.into(),
                line,
                name: name.into(),
            }];
            let got = problems(&map, &changes, &tested);
            if want.is_empty() {
                assert_eq!(
                    got,
                    Vec::<String>::new(),
                    "describe('fee') at line 1 is a declaration"
                );
            } else {
                assert!(
                    got.len() == 1 && got[0].contains(want),
                    "{file}:{line} {name}: {got:?}"
                );
            }
        }
    }

    #[test]
    fn criterion_test_warns_if_it_does_not_name_linked_code_before_the_next_test() {
        let (mut map, mut changes, tested) = fixture();
        let source = "test('smoke', () => other_fee());\ntest('charges', () => {\n  fee();\n});\n";
        let check_test = |map: &ChangeMap, changes: &Changes, tested: &HashSet<String>| {
            check(
                map,
                changes,
                tested,
                &|_| Some(SPEC.into()),
                &|_| Some(source.into()),
                &|_| true,
            )
        };
        let test = &mut map.criteria[0].tests[0];
        test.line = 1;
        test.name = "smoke".into();
        assert_eq!(
            check_test(&map, &changes, &tested),
            (
                vec![],
                vec!["REF-1: test a.test.ts:1 smoke names none of N1, fee".into()]
            )
        );
        map.criteria[0].tests[0].line = 2;
        map.criteria[0].tests[0].name = "charges".into();
        assert_eq!(check_test(&map, &changes, &tested), (vec![], vec![]));

        map.criteria[0].tests[0].line = 1;
        map.criteria[0].tests[0].name = "smoke".into();
        map.nodes[0].symbol = "settings.yaml".into();
        map.nodes[0].touched_by_test = false;
        for site in &mut map.nodes[0].sites {
            site.file = "settings.yaml".into();
        }
        for u in &mut changes.units[..2] {
            u.file = "settings.yaml".into();
            u.ident = None;
        }
        map.callouts.clear();
        assert_eq!(check_test(&map, &changes, &tested), (vec![], vec![]));
    }

    #[test]
    fn criteria_sharing_a_test_file_read_it_once() {
        let (mut map, changes, tested) = fixture();
        let mut second = map.criteria[0].clone();
        second.id = "REF-2".into();
        second.tests[0].line = 4;
        second.tests[0].name = "second".into();
        map.nodes[0].criteria.push(second.id.clone());
        map.criteria.push(second);

        let reads = std::cell::Cell::new(0);
        let read_head = |file: &str| {
            assert_eq!(file, "a.test.ts");
            reads.set(reads.get() + 1);
            Some(TEST_FILE.to_owned())
        };
        let (problems, warnings) = check(
            &map,
            &changes,
            &tested,
            &|_| Some(SPEC.into()),
            &read_head,
            &|_| true,
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn comment_only_node_cannot_link_a_criterion() {
        let (mut map, changes, tested) = fixture();
        map.nodes[1].criteria.push("REF-1".into());
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["N2: only touches comments, so it must not link a criterion"]
        );
    }

    #[test]
    fn status_must_agree_with_links() {
        let (mut map, changes, tested) = fixture();
        map.criteria[0].status = Status::Missing;
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["REF-1: status missing but N1 link it"]
        );
        map.criteria[0].status = Status::Implemented;
        map.nodes[0].criteria.clear();
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["REF-1: status implemented but no node links it"]
        );
    }

    #[test]
    fn ids_and_shas_are_checked() {
        let (mut map, changes, tested) = fixture();
        map.base = "abc".into();
        map.criteria[0].id = "R1".into();
        map.nodes[0].criteria = vec!["R1".into()];
        let got = problems(&map, &changes, &tested);
        assert!(
            got.iter().any(|p| p.starts_with("base must be a full")),
            "{got:?}"
        );
        assert!(
            got.iter().any(|p| p.starts_with("criterion id \"R1\"")),
            "{got:?}"
        );
    }

    #[test]
    fn a_node_needs_a_symbol() {
        let (mut map, changes, tested) = fixture();
        map.nodes[0].symbol = " ".into();
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["N1: symbol is empty"]
        );
    }

    #[test]
    fn a_change_to_tests_only_maps_to_no_nodes() {
        let (mut map, mut changes, tested) = fixture();
        changes.units.clear();
        map.nodes.clear();
        map.criteria.clear();
        map.tour.clear();
        map.callouts.clear();
        assert_eq!(problems(&map, &changes, &tested), Vec::<String>::new());
    }

    #[test]
    fn coverage_is_per_changed_line() {
        let (mut map, changes, tested) = fixture();
        map.nodes[0].sites[0].end = 10;
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["not covered: a.ts:11-12 (fee) belongs to no node"],
            "a site touching one line of a hunk does not cover the rest"
        );
    }

    #[test]
    fn a_line_shared_by_two_tests_can_reference_either() {
        let (mut map, changes, tested) = fixture();
        for (name, ok) in [("second", true), ("first", true), ("third", false)] {
            map.criteria[0].tests = vec![TestRef {
                file: "a.test.ts".into(),
                line: 4,
                name: name.into(),
            }];
            let got = problems(&map, &changes, &tested);
            assert_eq!(got.is_empty(), ok, "{name}: {got:?}");
        }
    }

    #[test]
    fn deleted_files_need_exactly_one_node() {
        let (mut map, mut changes, tested) = fixture();
        changes.deleted = vec!["old.ts".into()];
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["not covered: deleted file old.ts belongs to no node"]
        );
        let mut gone = node("N3", &[], false, &[]);
        gone.deletions = vec![Deletion {
            file: "old.ts".into(),
        }];
        map.nodes.push(gone.clone());
        map.tour.push("N3".into());
        assert_eq!(problems(&map, &changes, &tested), Vec::<String>::new());
        map.nodes[1].deletions = vec![Deletion {
            file: "old.ts".into(),
        }];
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["covered twice: deleted file old.ts is in N2, N3"]
        );
        map.nodes[1].deletions = vec![Deletion {
            file: "kept.ts".into(),
        }];
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["N2: deletion kept.ts is not a deleted non-test file in base...head"]
        );
    }

    #[test]
    fn moves_need_exactly_one_node() {
        let (mut map, mut changes, tested) = fixture();
        let mv = Rename {
            from: "a.ts".into(),
            to: "b.ts".into(),
        };
        changes.renames = vec![mv.clone()];
        assert_eq!(
            problems(&map, &changes, &tested),
            vec!["not covered: move a.ts -> b.ts belongs to no node"]
        );
        map.nodes[1].renames = vec![mv.clone()];
        assert_eq!(problems(&map, &changes, &tested), Vec::<String>::new());
        map.nodes[0].renames = vec![mv];
        assert_eq!(
            problems(&map, &changes, &tested),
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
                r#"{{"version":1,"base":"{base}","head":"{head}","criteria":[],"nodes":[],"edges":[],"tour":[]}}"#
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

    #[test]
    fn slugs_match_github_anchors() {
        assert_eq!(
            slug("03 Trade log and daily settlement"),
            "03-trade-log-and-daily-settlement"
        );
        assert_eq!(
            slug("Why the rate is flat, and not 25 / 30 / 35"),
            "why-the-rate-is-flat-and-not-25--30--35"
        );
        assert_eq!(slug("The referrer gets: 25%"), "the-referrer-gets-25");
    }
}
