//! Scan committed source for the catalogue's Postgres, Effect and Drizzle patterns.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

use crate::git::Git;
use crate::rules::Rules;
use crate::scope::{Binding, Scope, under};
use crate::symbols::{self, Parsed, Role};

use super::Cite;

#[derive(Deserialize)]
struct Rule {
    id: String,
    #[serde(rename = "match")]
    patterns: Vec<String>,
    pending: Option<String>,
}

struct Patterns {
    by_id: BTreeMap<String, Vec<Regex>>,
    pending: Regex,
}

impl Patterns {
    fn load() -> Result<Self> {
        let rules: Vec<Rule> = serde_json::from_str(include_str!("../../fv-rules.json"))?;
        let mut by_id = BTreeMap::new();
        let mut pending = None;
        for rule in rules {
            if let Some(pattern) = rule.pending {
                pending = Some(Regex::new(&pattern)?);
            }
            let patterns = rule
                .patterns
                .iter()
                .map(|p| Regex::new(p))
                .collect::<Result<_, _>>()?;
            by_id.insert(rule.id, patterns);
        }
        Ok(Self {
            by_id,
            pending: pending.context("missing pending-status regex")?,
        })
    }

    fn matches<'a>(&'a self, id: &str, source: &'a str) -> impl Iterator<Item = Captures<'a>> {
        self.by_id[id]
            .iter()
            .flat_map(move |re| re.captures_iter(source))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Ord, PartialOrd, Serialize)]
pub(super) struct Detection {
    pub pattern: String,
    #[serde(flatten)]
    pub cite: Cite,
    pub table: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Facts {
    pub base: String,
    pub head: String,
    pub groups: Vec<Vec<String>>,
    pub detections: Vec<Detection>,
}

pub(super) struct Scan {
    pub facts: Facts,
    /// Includes supporting evidence used for action citations but not used as triggers.
    pub evidence: Vec<Detection>,
}

struct File {
    parsed: Parsed,
    hits: Vec<Detection>,
}

impl File {
    fn add(&mut self, pattern: &str, path: &str, line: usize, table: Option<&str>) {
        self.hits.push(Detection {
            pattern: pattern.to_owned(),
            cite: Cite {
                path: path.to_owned(),
                line,
                symbol: self
                    .parsed
                    .symbol_at(line)
                    .map_or("", |s| &s.name)
                    .to_owned(),
            },
            table: table.map(str::to_owned),
        });
    }

    fn same_symbol(&self, a: usize, b: usize) -> bool {
        self.parsed
            .symbol_at(a)
            .is_some_and(|a| self.parsed.symbol_at(b) == Some(a))
    }
}

// Regexes identify spelling and capture table names. The syntax tree limits chained
// methods to the same SQL statement, including nested predicates and optional semicolons.
fn method_call(root: Node<'_>, dot: usize) -> Option<Node<'_>> {
    let mut node = root.descendant_for_byte_range(dot, dot + 1)?;
    loop {
        if node.kind() == "member_expression"
            && node.child_by_field_name("object")?.end_byte() <= dot
            && dot < node.child_by_field_name("property")?.start_byte()
        {
            let call = node.parent()?;
            return (call.kind() == "call_expression"
                && call.child_by_field_name("function") == Some(node))
            .then_some(call);
        }
        node = node.parent()?;
    }
}

fn inner_call(call: Node<'_>) -> Option<Node<'_>> {
    call.child_by_field_name("function")?
        .child_by_field_name("object")
        .filter(|n| n.kind() == "call_expression")
}

fn outer_call(call: Node<'_>) -> Option<Node<'_>> {
    let member = call.parent()?;
    let outer = member.parent()?;
    (member.kind() == "member_expression"
        && member.child_by_field_name("object") == Some(call)
        && outer.kind() == "call_expression"
        && outer.child_by_field_name("function") == Some(member))
    .then_some(outer)
}

fn method<'s>(call: Node<'_>, source: &'s str) -> Option<&'s str> {
    call.child_by_field_name("function")?
        .child_by_field_name("property")?
        .utf8_text(source.as_bytes())
        .ok()
}

fn scan_file(path: &str, source: &str, patterns: &Patterns) -> Result<File> {
    let parsed = symbols::parse(path, source)?.context("source has no parser")?;
    // Preserve byte offsets and line breaks while masking comments.
    let mut starts = vec![0];
    starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
    let mut masked = source.as_bytes().to_vec();
    for &(a, start, b, end) in &parsed.comments {
        for b in &mut masked[starts[a] + start..starts[b] + end] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    let masked = String::from_utf8(masked)?;
    let line = |byte| starts.partition_point(|&start| start <= byte);
    let mut file = File {
        parsed,
        hits: Vec::new(),
    };
    for id in [
        "tx-boundary",
        "lock-timeout",
        "savepoint-fallback",
        "cutoff-query",
        "ledger-insert",
        "balance-add",
    ] {
        for m in patterns.matches(id, &masked) {
            let Some(hit) = m.get(0) else { continue };
            file.add(
                id,
                path,
                line(hit.start()),
                m.name("table").map(|t| t.as_str()),
            );
        }
    }
    let tx: Vec<_> = file
        .hits
        .iter()
        .filter(|h| h.pattern == "tx-boundary")
        .map(|h| h.cite.line)
        .collect();
    let fallback: Vec<_> = file
        .hits
        .iter()
        .filter(|h| {
            h.pattern == "savepoint-fallback"
                && !tx.iter().any(|&t| file.same_symbol(t, h.cite.line))
        })
        .map(|h| h.cite.line)
        .collect();
    file.hits
        .retain(|h| h.pattern != "savepoint-fallback" || !fallback.contains(&h.cite.line));

    let mut cron = [Vec::new(), Vec::new()];
    for (pattern, lines) in patterns.by_id["cron-retry"].iter().zip(&mut cron) {
        lines.extend(pattern.find_iter(&masked).map(|m| line(m.start())));
    }
    if cron.iter().all(|lines| !lines.is_empty()) {
        for (id, lines) in ["cron-job", "effect-retry"].into_iter().zip(cron) {
            for l in lines {
                file.add(id, path, l, None);
            }
        }
    }

    let Some(lang @ (symbols::Lang::TypeScript | symbols::Lang::Tsx)) = symbols::Lang::of(path)
    else {
        return Ok(file);
    };
    let mut parser = Parser::new();
    parser.set_language(&lang.language())?;
    let tree = parser
        .parse(source, None)
        .context("reading SQL statement syntax")?;
    let root = tree.root_node();
    let from: BTreeMap<_, _> = patterns
        .matches("pending-read", &masked)
        .filter_map(|m| {
            Some((
                method_call(root, m.get(0)?.start())?.id(),
                (line(m.get(0)?.start()), m.name("table")?.as_str()),
            ))
        })
        .collect();
    for &(l, table) in from.values() {
        file.add("pending-read", path, l, Some(table));
    }
    let mut locks = Vec::new();
    for m in patterns
        .matches("row-lock", &masked)
        .filter_map(|m| m.get(0))
    {
        let l = line(m.start());
        let table = method_call(root, m.start())
            .and_then(inner_call)
            .into_iter()
            .flat_map(|call| std::iter::successors(Some(call), |&n| inner_call(n)))
            .find_map(|n| from.get(&n.id()))
            .filter(|(at, _)| l.saturating_sub(*at) <= 10)
            .map(|&(_, table)| table);
        file.add("row-lock", path, l, table);
        locks.push((m.start(), l, table));
    }
    for m in patterns.matches("rmw-progress", &masked) {
        let (Some(hit), Some(table)) = (m.get(0), m.name("table")) else {
            continue;
        };
        let Some(set) = method_call(root, hit.start())
            .and_then(outer_call)
            .filter(|&call| method(call, source) == Some("set"))
        else {
            continue;
        };
        let (l, table) = (line(hit.start()), table.as_str());
        let locked = locks.iter().any(|&(dot, at, locked_table)| {
            dot < hit.start() && locked_table == Some(table) && file.same_symbol(at, l)
        });
        if locked {
            file.add("rmw-progress", path, l, Some(table));
        }
        let arguments = |call: Node<'_>| {
            call.child_by_field_name("arguments")
                .map_or("", |n| &masked[n.byte_range()])
        };
        if patterns
            .matches("status-settle", arguments(set))
            .next()
            .is_some()
            && std::iter::successors(outer_call(set), |&n| outer_call(n)).any(|n| {
                method(n, source) == Some("where") && patterns.pending.is_match(arguments(n))
            })
            && file
                .hits
                .iter()
                .any(|h| h.pattern == "balance-add" && file.same_symbol(h.cite.line, l))
        {
            file.add("status-settle", path, l, Some(table));
            if !locked {
                file.add("unlocked-settle", path, l, Some(table));
            }
        }
    }
    for m in patterns.matches("table-definition", &masked) {
        let (Some(hit), Some(table)) = (m.get(0), m.name("table")) else {
            continue;
        };
        let Some(sym) = file.parsed.symbol_at(line(table.start())) else {
            continue;
        };
        let end = starts.get(sym.end).copied().unwrap_or(masked.len());
        for m in patterns
            .matches("created-at-now", &masked[hit.end()..end])
            .filter_map(|m| m.get(0))
        {
            let dot = hit.end() + m.start();
            let Some(call) = method_call(root, dot) else {
                continue;
            };
            let pair =
                std::iter::successors(call.parent(), |n| n.parent()).find(|n| n.kind() == "pair");
            if pair
                .and_then(|n| n.child_by_field_name("key"))
                .is_some_and(|key| {
                    matches!(
                        &source[key.byte_range()],
                        "createdAt" | "'createdAt'" | "\"createdAt\""
                    )
                })
            {
                file.add("created-at-now", path, line(dot), Some(table.as_str()));
                break;
            }
        }
    }
    Ok(file)
}

pub(super) fn scan(git: &Git, rules: &Rules, base: &str, head: &str) -> Result<Scan> {
    let diff = git.run(&[
        "diff",
        "--name-only",
        "-z",
        "--diff-filter=ACMRT",
        "--no-ext-diff",
        "--find-renames",
        "--end-of-options",
        &format!("{base}...{head}"),
        "--",
    ])?;
    let is_code = |path: &str| symbols::is_code(path) && !rules.is_test(path);
    let patterns = Patterns::load()?;
    let mut files = BTreeMap::new();
    for path in diff.split('\0').filter(|p| is_code(p)) {
        if let Some(source) = git.show(head, path) {
            files.insert(path.to_owned(), scan_file(path, &source, &patterns)?);
        }
    }
    let cutoffs: BTreeSet<_> = files
        .values()
        .flat_map(|f| &f.hits)
        .filter(|h| h.pattern == "cutoff-query")
        .filter_map(|h| h.table.clone())
        .collect();
    if !cutoffs.is_empty() {
        let query = format!(
            r"export[[:blank:]]+const[[:blank:]]+({})[[:blank:]]*=[[:blank:]]*pgTable[[:blank:]]*\(",
            cutoffs
                .iter()
                .map(|t| regex::escape(t))
                .collect::<Vec<_>>()
                .join("|")
        );
        let definitions =
            git.run_or_empty(&["grep", "-l", "-z", "-E", "-e", &query, head, "--"])?;
        for path in definitions
            .split('\0')
            .filter_map(|s| s.strip_prefix(head)?.strip_prefix(':'))
            .filter(|p| is_code(p))
        {
            if !files.contains_key(path)
                && let Some(source) = git.show(head, path)
            {
                files.insert(path.to_owned(), scan_file(path, &source, &patterns)?);
            }
        }
    }
    let tables_with = |ids: &[&str]| -> BTreeSet<String> {
        files
            .values()
            .flat_map(|f| &f.hits)
            .filter(|h| ids.contains(&h.pattern.as_str()))
            .filter_map(|h| h.table.clone())
            .collect()
    };
    let ledgers = tables_with(&["rmw-progress", "status-settle"]);
    let now = tables_with(&["created-at-now"]);
    for file in files.values_mut() {
        file.hits.retain(|h| match h.pattern.as_str() {
            "ledger-insert" => h.table.as_ref().is_some_and(|t| ledgers.contains(t)),
            "created-at-now" => h.table.as_ref().is_some_and(|t| cutoffs.contains(t)),
            "cutoff-query" => h.table.as_ref().is_some_and(|t| now.contains(t)),
            _ => true,
        });
        let writers: Vec<_> = file
            .hits
            .iter()
            .filter(|h| {
                h.pattern == "tx-boundary"
                    && file.hits.iter().any(|i| {
                        i.pattern == "ledger-insert" && file.same_symbol(h.cite.line, i.cite.line)
                    })
            })
            .cloned()
            .collect();
        file.hits.extend(writers.into_iter().map(|mut h| {
            h.pattern = "writer-transaction".to_owned();
            h
        }));
    }
    let groups = groups(git, head, &files)?;
    let mut evidence: Vec<_> = files.into_values().flat_map(|f| f.hits).collect();
    evidence.sort_unstable();
    evidence.dedup();
    let mut detections: Vec<_> = evidence
        .iter()
        .filter_map(|h| {
            let mut h = h.clone();
            match h.pattern.as_str() {
                "balance-add" | "pending-read" | "unlocked-settle" | "writer-transaction" => {
                    return None;
                }
                "cron-job" | "effect-retry" => h.pattern = "cron-retry".to_owned(),
                "cutoff-query" => h.pattern = "created-at-now".to_owned(),
                _ => {}
            }
            Some(h)
        })
        .collect();
    detections.sort_unstable();
    detections.dedup();
    Ok(Scan {
        facts: Facts {
            base: base.to_owned(),
            head: head.to_owned(),
            groups,
            detections,
        },
        evidence,
    })
}

fn groups(git: &Git, head: &str, files: &BTreeMap<String, File>) -> Result<Vec<Vec<String>>> {
    let paths: Vec<_> = files.keys().collect();
    let mut edges = vec![Vec::new(); paths.len()];
    let mut connect = |a: usize, b: usize| {
        if a != b {
            edges[a].push(b);
            edges[b].push(a);
        }
    };
    let mut first = BTreeMap::new();
    let mut scope = None;
    for (i, &path) in paths.iter().enumerate() {
        let file = &files[path];
        for h in &file.hits {
            if !matches!(h.pattern.as_str(), "pending-read" | "balance-add")
                && let Some(table) = &h.table
            {
                let j = *first.entry(table).or_insert(i);
                connect(i, j);
            }
        }
        if file.hits.iter().any(|h| h.pattern == "cron-job") {
            if scope.is_none() {
                scope = Some(Scope::load(git, head)?);
            }
            let scope = scope.as_ref().context("loading import scope")?;
            for (j, &other) in paths.iter().enumerate().filter(|(j, _)| *j != i) {
                let parsed = &file.parsed;
                if files[other].parsed.symbols.iter().any(|s| {
                    parsed.imports.iter().any(|name| {
                        let original = parsed
                            .import_from
                            .get(name)
                            .and_then(|i| i.name.as_deref())
                            .unwrap_or(name);
                        (s.ident == original || original == "default" && s.exported)
                            && match scope.binding(path, parsed, name) {
                                Binding::File(target) => &target == other,
                                Binding::Package(dir) => under(other, &dir) && s.exported,
                                Binding::Unresolved => s.exported,
                                _ => false,
                            }
                    }) || parsed.identifiers.iter().any(|r| {
                        r.name == s.ident
                            && matches!(&r.role, Role::Member(alias)
                            if parsed.import_from.get(alias).is_some_and(|i| i.name.is_none()))
                            && scope.reaches(path, parsed, r, other, s)
                    })
                }) {
                    connect(i, j);
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut groups = Vec::new();
    for i in 0..paths.len() {
        if seen.insert(i) {
            let mut group = Vec::new();
            let mut pending = vec![i];
            while let Some(j) = pending.pop() {
                group.push(paths[j].clone());
                pending.extend(edges[j].iter().copied().filter(|&k| seen.insert(k)));
            }
            group.sort_unstable();
            groups.push(group);
        }
    }
    Ok(groups)
}
