//! Scan committed source for the supported Postgres, Effect and Drizzle patterns.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use anyhow::{Context, Result};
use regex::{Captures, Regex};
use serde::Deserialize;
use tree_sitter::Node;

use crate::facts;
use crate::git::Git;
use crate::rules::Rules;
use crate::symbols::{self, Parsed};

use super::Cite;
use super::statement::{self, Source, Syntax, Timestamp, Transaction};

#[derive(Deserialize)]
struct Rule {
    id: String,
    #[serde(rename = "match")]
    patterns: Vec<String>,
    prefix: Option<String>,
}

pub(super) struct Patterns {
    by_id: BTreeMap<String, Vec<Regex>>,
    table_prefix: String,
}

impl Patterns {
    pub(super) fn load() -> Result<Self> {
        let rules: Vec<Rule> = serde_json::from_str(include_str!("../../fv-rules.json"))?;
        let rule = |id| {
            rules
                .iter()
                .find(|r| r.id == id)
                .with_context(|| format!("missing FV rule {id}"))
        };
        let table_prefix = rule("table-definition")?
            .prefix
            .clone()
            .context("missing table definition prefix")?;
        let mut by_id = BTreeMap::new();
        for rule in rules {
            let patterns = rule
                .patterns
                .iter()
                .map(|p| Regex::new(p))
                .collect::<Result<_, _>>()?;
            by_id.insert(rule.id, patterns);
        }
        Ok(Self {
            by_id,
            table_prefix,
        })
    }

    pub(super) fn matches<'a>(
        &'a self,
        id: &str,
        source: &'a str,
    ) -> impl Iterator<Item = Captures<'a>> {
        self.by_id[id]
            .iter()
            .flat_map(move |re| re.captures_iter(source))
    }
}

pub(super) struct Scan {
    pub files: BTreeMap<String, File>,
    /// Changed head line ranges per file, from the diff.
    pub changed: BTreeMap<String, Vec<(usize, usize)>>,
}

pub(super) struct File {
    pub parsed: Rc<Parsed>,
    pub syntax: Syntax,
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

pub(super) fn inner_call(call: Node<'_>) -> Option<Node<'_>> {
    call.child_by_field_name("function")?
        .child_by_field_name("object")
        .filter(|n| n.kind() == "call_expression")
}

pub(super) fn outer_call(call: Node<'_>) -> Option<Node<'_>> {
    let member = call.parent()?;
    let outer = member.parent()?;
    (member.kind() == "member_expression"
        && member.child_by_field_name("object") == Some(call)
        && outer.kind() == "call_expression"
        && outer.child_by_field_name("function") == Some(member))
    .then_some(outer)
}

pub(super) fn method<'s>(call: Node<'_>, source: &'s str) -> Option<&'s str> {
    call.child_by_field_name("function")?
        .child_by_field_name("property")?
        .utf8_text(source.as_bytes())
        .ok()
}

/// Transactions, SQL statements and timestamp columns of one file at head.
fn scan_file(
    path: &str,
    source: &str,
    parsed: &Parsed,
    root: Node<'_>,
    patterns: &Patterns,
) -> Result<Syntax> {
    if !symbols::tracks_imports(path) {
        return Ok(Syntax::default());
    }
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
    let line = |byte: usize| starts.partition_point(|&start| start <= byte);
    let cite = |byte: usize| Cite {
        path: path.to_owned(),
        line: line(byte),
        symbol: statement::enclosing(parsed, byte)
            .map_or_else(String::new, |i| parsed.symbols[i].name.clone()),
    };
    // Transaction boundaries: (byte, scoped helper, explicit `transaction(` call).
    let boundaries: Vec<(usize, bool, bool)> = patterns
        .matches("tx-boundary", &masked)
        .filter_map(|m| {
            Some((
                m.get(0)?.start(),
                m.name("scoped").is_some(),
                m.name("explicit").is_some(),
            ))
        })
        .collect();
    let transactions: Vec<_> = boundaries
        .iter()
        .filter_map(|&(byte, scoped, explicit)| {
            let node = root.descendant_for_byte_range(byte, byte + 1)?;
            let call = std::iter::successors(Some(node), |n| n.parent()).find(|n| {
                n.kind() == "call_expression"
                    && n.child_by_field_name("function").is_some_and(|callee| {
                        callee.start_byte() == byte
                            || callee
                                .child_by_field_name("property")
                                .is_some_and(|property| property.start_byte() == byte)
                    })
            })?;
            // A transaction combinator passed as an argument wraps the enclosing call.
            let span = if explicit {
                call
            } else {
                call.parent()
                    .filter(|n| n.kind() == "arguments")
                    .and_then(|n| n.parent())
                    .filter(|n| n.kind() == "call_expression")
                    .unwrap_or(call)
            };
            Some((span.byte_range(), scoped, byte))
        })
        .collect();
    let tx_at = |byte| {
        transactions
            .iter()
            .filter(|(span, _, _)| span.contains(&byte))
            // A scoped helper uses an enclosing transaction if there is one.
            .min_by_key(|(span, scoped, _)| (*scoped, span.len()))
    };
    let timeouts: Vec<usize> = patterns
        .matches("lock-timeout", &masked)
        .filter_map(|m| m.get(0).map(|m| m.start()))
        .collect();
    let txs = transactions
        .iter()
        .map(|(span, scoped, at)| {
            let source = Source {
                cite: cite(*at),
                end: line(span.end - 1),
            };
            Transaction {
                id: format!(
                    "{path}:{}:{}",
                    source.cite.line,
                    at - starts[source.cite.line - 1] + 1
                ),
                source,
                timeouts: timeouts
                    .iter()
                    .filter(|&&t| tx_at(t).is_some_and(|tx| tx.2 == *at))
                    .map(|&t| cite(t))
                    .collect(),
                span: span.clone(),
                scoped: *scoped,
            }
        })
        .collect();
    let mut syntax = statement::scan(root, source, &masked, path, parsed, txs, patterns);
    for m in patterns.matches("table-definition", &masked) {
        let (Some(hit), Some(table)) = (m.get(0), m.name("table")) else {
            continue;
        };
        let Some(symbol) = statement::enclosing(parsed, table.start()) else {
            continue;
        };
        let end = parsed.symbols[symbol].bytes.end;
        for m in patterns
            .matches("created-at-now", &masked[hit.end()..end])
            .filter_map(|m| m.get(0))
        {
            let dot = hit.end() + m.start();
            let Some(call) = method_call(root, dot) else {
                continue;
            };
            let key = std::iter::successors(call.parent(), |n| n.parent())
                .find(|n| n.kind() == "pair")
                .and_then(|n| n.child_by_field_name("key"));
            if let Some(key) = key {
                syntax.timestamps.push(Timestamp {
                    cite: cite(dot),
                    table: table.as_str().to_owned(),
                    column: source[key.byte_range()]
                        .trim_matches(['\'', '"'])
                        .to_owned(),
                    visibility: "stamped at transaction start, visible at commit",
                });
            }
        }
    }
    Ok(syntax)
}

pub(super) fn scan(
    git: &Git,
    rules: &Rules,
    base: &str,
    head: &str,
    patterns: &Patterns,
) -> Result<Scan> {
    let mut syntaxes = BTreeMap::new();
    let changes = facts::changes_in_with(
        git,
        rules,
        base,
        head,
        None,
        |path, source, parsed, tree| {
            syntaxes.insert(
                path.to_owned(),
                scan_file(path, source, parsed, tree.root_node(), patterns)?,
            );
            Ok(())
        },
    )?;
    let mut changed: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    for unit in &changes.units {
        changed
            .entry(unit.file.clone())
            .or_default()
            .push((unit.start as usize, unit.end as usize));
    }
    let mut files: BTreeMap<_, _> = changes
        .files
        .into_iter()
        .filter_map(|f| {
            let parsed = f.parsed?;
            let syntax = syntaxes.remove(&f.path)?;
            Some((f.path, File { parsed, syntax }))
        })
        .collect();
    let tables: BTreeSet<_> = files
        .values()
        .flat_map(|f| &f.syntax.statements)
        .flat_map(|s| s.all())
        .map(|s| s.table.clone())
        .collect();
    if !tables.is_empty() {
        let mut args = vec![
            "grep",
            "-I",
            "-z",
            "-E",
            "-e",
            &patterns.table_prefix,
            head,
            "--",
        ];
        args.extend(symbols::code_globs().filter(|glob| symbols::tracks_imports(glob)));
        let definitions = git.run_or_empty(&args)?;
        let mut matches = definitions.as_str();
        let mut paths = BTreeSet::new();
        // With -z, git separates the filename from the matched line with a NUL.
        while let Some(((file, line), rest)) = matches.split_once('\0').and_then(|(file, lines)| {
            lines
                .split_once('\n')
                .map(|(line, rest)| ((file, line), rest))
        }) {
            matches = rest;
            let Some(path) = file.strip_prefix(head).and_then(|f| f.strip_prefix(':')) else {
                continue;
            };
            if symbols::tracks_imports(path)
                && !rules.is_test(path)
                && !files.contains_key(path)
                && patterns
                    .matches("table-definition", line)
                    .any(|m| m.name("table").is_some_and(|t| tables.contains(t.as_str())))
            {
                paths.insert(path);
            }
        }
        let paths: Vec<_> = paths.into_iter().collect();
        let generated = facts::generated_paths(git, head, &paths)?;
        for path in paths.into_iter().filter(|p| !generated.contains(*p)) {
            let Some(source) = git.show(head, path) else {
                continue;
            };
            if let Some((parsed, tree)) = symbols::parse_with_tree(path, &source)? {
                let syntax = scan_file(path, &source, &parsed, tree.root_node(), patterns)?;
                if syntax.timestamps.iter().any(|t| tables.contains(&t.table)) {
                    files.insert(
                        path.to_owned(),
                        File {
                            parsed: Rc::new(parsed),
                            syntax,
                        },
                    );
                }
            }
        }
    }
    Ok(Scan { files, changed })
}
