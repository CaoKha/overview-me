//! Scan committed source for the catalogue's Postgres, Effect and Drizzle patterns.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use anyhow::{Context, Result};
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use tree_sitter::Node;

use crate::facts;
use crate::git::Git;
use crate::rules::Rules;
use crate::scope::Scope;
use crate::symbols::{self, Parsed, Role};

use super::Cite;

// These IDs come from composing rules within a file and symbol, rather than a regex.
const DERIVED_IDS: &[&str] = &[
    "cron-retry",         // a scheduled job with a retry in the same file
    "unlocked-settle",    // a settlement with a preceding unlocked pending read
    "same-settle-tx",     // the status update and credit share one transaction boundary
    "separate-settle-tx", // the status update and credit have different detected scopes
    "settle-tx-unknown",  // transaction sharing depends on the caller
    "writer-transaction", // a transaction boundary around a ledger insert symbol
    "unlocked-rmw",
    "locking-transaction",
    "lock-without-timeout",
    "transactional-ledger",
    "independent-ledger",
    "ledger-without-fallback",
];

#[derive(Deserialize)]
struct Rule {
    id: String,
    #[serde(rename = "match")]
    patterns: Vec<String>,
    pending: Option<String>,
    column: Option<String>,
    prefix: Option<String>,
}

pub(super) struct Patterns {
    by_id: BTreeMap<String, Vec<Regex>>,
    pending: Regex,
    created_at: String,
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
        let created_at = rule("created-at-now")?
            .column
            .clone()
            .context("missing timestamp column")?;
        let table_prefix = rule("table-definition")?
            .prefix
            .clone()
            .context("missing table definition prefix")?;
        let pending = Regex::new(
            rule("status-settle")?
                .pending
                .as_deref()
                .context("missing pending-status regex")?,
        )?;
        let column = regex::escape(&created_at);
        let mut by_id = BTreeMap::new();
        for rule in rules {
            let patterns = rule
                .patterns
                .iter()
                .map(|p| Regex::new(&p.replace("{{column}}", &column)))
                .collect::<Result<_, _>>()?;
            by_id.insert(rule.id, patterns);
        }
        Ok(Self {
            by_id,
            pending,
            created_at,
            table_prefix,
        })
    }

    pub(super) fn knows(&self, id: &str) -> bool {
        self.by_id.contains_key(id) || DERIVED_IDS.contains(&id)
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
    #[serde(skip)]
    pub symbol: Option<usize>,
    #[serde(skip)]
    pub byte: usize,
}

impl Detection {
    pub(super) fn at_anchor(&self, anchor: &Self) -> bool {
        self.cite.path == anchor.cite.path
            && self.symbol == anchor.symbol
            && (self.byte == anchor.byte || (self.symbol.is_some() && self.byte < anchor.byte))
            && self.table == anchor.table
    }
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
    parsed: Rc<Parsed>,
    hits: Vec<Detection>,
}

struct Hits<'a> {
    path: &'a str,
    parsed: &'a Parsed,
    starts: Vec<usize>,
    hits: Vec<Detection>,
}

impl Hits<'_> {
    fn line(&self, byte: usize) -> usize {
        self.starts.partition_point(|&start| start <= byte)
    }

    fn symbol(&self, byte: usize) -> Option<usize> {
        // Symbols are collected children first, so the last enclosing declaration is outermost.
        self.parsed
            .symbols
            .iter()
            .rposition(|s| s.bytes.contains(&byte))
    }

    fn add(&mut self, pattern: &str, byte: usize, table: Option<&str>) {
        self.add_hit(pattern, byte, table, self.symbol(byte));
    }

    fn add_hit(&mut self, pattern: &str, byte: usize, table: Option<&str>, symbol: Option<usize>) {
        self.hits.push(Detection {
            pattern: pattern.to_owned(),
            cite: Cite {
                path: self.path.to_owned(),
                line: self.line(byte),
                symbol: symbol
                    .map_or("", |i| &self.parsed.symbols[i].name)
                    .to_owned(),
            },
            table: table.map(str::to_owned),
            symbol,
            byte,
        });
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

fn scan_file(
    path: &str,
    source: &str,
    parsed: &Parsed,
    root: Node<'_>,
    patterns: &Patterns,
) -> Result<Vec<Detection>> {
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
    let mut file = Hits {
        path,
        parsed,
        starts,
        hits: Vec::new(),
    };
    let mut scoped_transactions = BTreeSet::new();
    let mut explicit_transactions = BTreeSet::new();
    for id in [
        "tx-boundary",
        "lock-timeout",
        "savepoint-fallback",
        "cutoff-query",
        "ledger-insert",
        "balance-add",
        "cron-job",
        "effect-retry",
    ] {
        for m in patterns.matches(id, &masked) {
            if let Some(hit) = m.get(0) {
                file.add(id, hit.start(), m.name("table").map(|t| t.as_str()));
                if id == "tx-boundary" && m.name("scoped").is_some() {
                    scoped_transactions.insert(hit.start());
                }
                if id == "tx-boundary" && m.name("explicit").is_some() {
                    explicit_transactions.insert(hit.start());
                }
            }
        }
    }
    let tx_symbols: BTreeSet<_> = file
        .hits
        .iter()
        .filter(|h| h.pattern == "tx-boundary")
        .filter_map(|h| h.symbol)
        .collect();
    let cron_retry = ["cron-job", "effect-retry"]
        .iter()
        .all(|id| file.hits.iter().any(|h| h.pattern == *id));
    file.hits.retain(|h| match h.pattern.as_str() {
        "savepoint-fallback" => h.symbol.is_some_and(|s| tx_symbols.contains(&s)),
        "cron-job" | "effect-retry" => cron_retry,
        _ => true,
    });

    if !symbols::tracks_imports(path) {
        return Ok(file.hits);
    }
    let transactions: Vec<_> = file
        .hits
        .iter()
        .filter(|h| h.pattern == "tx-boundary")
        .filter_map(|h| {
            let node = root.descendant_for_byte_range(h.byte, h.byte + 1)?;
            let call = std::iter::successors(Some(node), |n| n.parent()).find(|n| {
                n.kind() == "call_expression"
                    && n.child_by_field_name("function").is_some_and(|callee| {
                        callee.start_byte() == h.byte
                            || callee
                                .child_by_field_name("property")
                                .is_some_and(|property| property.start_byte() == h.byte)
                    })
            })?;
            // A transaction combinator passed as an argument wraps the enclosing call.
            let span = if explicit_transactions.contains(&h.byte) {
                call
            } else {
                call.parent()
                    .filter(|n| n.kind() == "arguments")
                    .and_then(|n| n.parent())
                    .filter(|n| n.kind() == "call_expression")
                    .unwrap_or(call)
            };
            Some((
                span.byte_range(),
                scoped_transactions.contains(&h.byte),
                h.byte,
            ))
        })
        .collect();
    let tx_at = |byte| {
        transactions
            .iter()
            .filter(|(span, _, _)| span.contains(&byte))
            // A scoped helper uses an enclosing transaction if there is one.
            .min_by_key(|(span, scoped, _)| (*scoped, span.len()))
    };
    let arguments = |call: Node<'_>| {
        call.child_by_field_name("arguments")
            .map_or("", |n| &masked[n.byte_range()])
    };
    let from: BTreeMap<_, _> = patterns
        .matches("pending-read", &masked)
        .filter_map(|m| {
            let byte = m.get(0)?.start();
            let call = method_call(root, byte)?;
            Some((call.id(), (call, byte, m.name("table")?.as_str())))
        })
        .collect();
    let mut reads = Vec::new();
    let mut unlocked_reads = Vec::new();
    for &(call, byte, table) in from.values() {
        file.add("pending-read", byte, Some(table));
        let chain = std::iter::successors(Some(call), |&n| outer_call(n));
        if !std::iter::successors(inner_call(call), |&n| inner_call(n))
            .any(|n| method(n, source) == Some("select"))
        {
            continue;
        }
        let has_for = chain.clone().any(|n| method(n, source) == Some("for"));
        let enclosing = chain.clone().last().and_then(|n| n.parent());
        // A query saved for later execution can have a lock added at the use site.
        let unlocked = !has_for
            && !enclosing.is_some_and(|n| {
                matches!(n.kind(), "variable_declarator" | "assignment_expression")
            });
        reads.push((byte, table, file.symbol(byte), unlocked));
        if chain
            .clone()
            .any(|n| method(n, source) == Some("where") && patterns.pending.is_match(arguments(n)))
            && !has_for
            && enclosing
                .is_some_and(|n| matches!(n.kind(), "await_expression" | "yield_expression"))
        {
            unlocked_reads.push((byte, table, file.symbol(byte)));
        }
    }
    for (byte, call) in patterns.matches("row-lock", &masked).filter_map(|m| {
        let byte = m.get(0)?.start();
        Some((byte, method_call(root, byte)?))
    }) {
        let l = file.line(byte);
        let table = inner_call(call)
            .into_iter()
            .flat_map(|call| std::iter::successors(Some(call), |&n| inner_call(n)))
            .find_map(|n| from.get(&n.id()))
            .filter(|(_, at, _)| l.saturating_sub(file.line(*at)) <= 10)
            .map(|&(_, _, table)| table);
        file.add("row-lock", byte, table);
        if let Some(tx) = tx_at(byte) {
            let has_timeout = file.hits.iter().any(|h| {
                h.pattern == "lock-timeout"
                    && tx_at(h.byte) == Some(tx)
                    && (h.byte < byte
                        || transactions
                            .iter()
                            .any(|(span, _, at)| *at == h.byte && span.contains(&byte)))
            });
            file.add("locking-transaction", byte, table);
            if !has_timeout {
                file.add("lock-without-timeout", byte, table);
            }
        }
    }
    let ledger_writes: Vec<_> = file
        .hits
        .iter()
        .filter(|h| h.pattern == "ledger-insert")
        .cloned()
        .collect();
    for insert in ledger_writes {
        let Some(symbol) = insert.symbol.filter(|s| tx_symbols.contains(s)) else {
            continue;
        };
        let table = insert.table.as_deref();
        file.add("transactional-ledger", insert.byte, table);
        // An explicit transaction nested in the caller, or separate from its charge, can commit on its own.
        if let Some(tx) = tx_at(insert.byte)
            && explicit_transactions.contains(&tx.2)
            && transactions.iter().any(|other| {
                other != tx
                    && !other.1
                    && (other.0.contains(&insert.byte)
                        || file.hits.iter().any(|h| {
                            h.pattern == "balance-add"
                                && h.symbol == Some(symbol)
                                && tx_at(h.byte) == Some(other)
                        }))
            })
        {
            file.add("independent-ledger", insert.byte, table);
        }
        if !file
            .hits
            .iter()
            .any(|h| h.pattern == "savepoint-fallback" && h.symbol == Some(symbol))
        {
            file.add("ledger-without-fallback", insert.byte, table);
        }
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
        let byte = hit.start();
        let table = table.as_str();
        let symbol = file.symbol(byte);
        let tx = tx_at(byte);
        if let Some((_, _, _, unlocked)) = reads
            .iter()
            .copied()
            .filter(|&(at, read_table, read_symbol, _)| {
                at < byte
                    && read_table == table
                    && read_symbol == symbol
                    && symbol.is_some()
                    && tx.is_some()
                    && tx_at(at) == tx
            })
            .max_by_key(|&(at, _, _, _)| at)
        {
            file.add_hit("rmw-progress", byte, Some(table), symbol);
            if unlocked {
                file.add_hit("unlocked-rmw", byte, Some(table), symbol);
            }
        }
        let locked = symbol.is_some()
            && file.hits.iter().any(|h| {
                h.pattern == "row-lock"
                    && h.byte < byte
                    && h.symbol == symbol
                    && h.table.as_deref() == Some(table)
            });
        if symbol.is_none()
            || patterns
                .matches("status-settle", arguments(set))
                .next()
                .is_none()
            || !std::iter::successors(outer_call(set), |&n| outer_call(n)).any(|n| {
                method(n, source) == Some("where") && patterns.pending.is_match(arguments(n))
            })
        {
            continue;
        }
        let credits: Vec<_> = file
            .hits
            .iter()
            .filter(|h| h.pattern == "balance-add" && h.symbol == symbol)
            .collect();
        if credits.is_empty() {
            continue;
        }
        let mut credit_transactions = credits.iter().map(|h| tx_at(h.byte));
        let separate = credit_transactions.clone().any(|credit_tx| {
            // Distinct scoped helpers can use the same caller transaction.
            tx != credit_tx && !matches!((tx, credit_tx), (Some((_, true, _)), Some((_, true, _))))
        });
        let tx_pattern = if separate {
            "separate-settle-tx"
        } else if tx.is_some() && credit_transactions.all(|credit_tx| tx == credit_tx) {
            "same-settle-tx"
        } else {
            "settle-tx-unknown"
        };
        file.add_hit("status-settle", byte, Some(table), symbol);
        file.add_hit(tx_pattern, byte, Some(table), symbol);
        if !locked
            && unlocked_reads.iter().any(|&(at, read_table, read_symbol)| {
                at < byte && read_table == table && read_symbol == symbol
            })
        {
            file.add_hit("unlocked-settle", byte, Some(table), symbol);
        }
    }
    for m in patterns.matches("table-definition", &masked) {
        let (Some(hit), Some(table)) = (m.get(0), m.name("table")) else {
            continue;
        };
        let Some(symbol) = file.symbol(table.start()) else {
            continue;
        };
        let end = file.parsed.symbols[symbol].bytes.end;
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
                    source[key.byte_range()].trim_matches(['\'', '"']) == patterns.created_at
                })
            {
                file.add_hit("created-at-now", dot, Some(table.as_str()), Some(symbol));
                break;
            }
        }
    }
    Ok(file.hits)
}

pub(super) fn scan(
    git: &Git,
    rules: &Rules,
    base: &str,
    head: &str,
    patterns: &Patterns,
) -> Result<Scan> {
    let mut hits = BTreeMap::new();
    let changes = facts::changes_in_with(
        git,
        rules,
        base,
        head,
        None,
        |path, source, parsed, tree| {
            hits.insert(
                path.to_owned(),
                scan_file(path, source, parsed, tree.root_node(), patterns)?,
            );
            Ok(())
        },
    )?;
    let mut files: BTreeMap<_, _> = changes
        .files
        .into_iter()
        .filter_map(|f| {
            let parsed = f.parsed?;
            let detections = hits.remove(&f.path)?;
            Some((
                f.path,
                File {
                    parsed: Rc::new(parsed),
                    hits: detections,
                },
            ))
        })
        .collect();
    let cutoffs: BTreeSet<_> = files
        .values()
        .flat_map(|f| &f.hits)
        .filter(|h| h.pattern == "cutoff-query")
        .filter_map(|h| h.table.clone())
        .collect();
    if !cutoffs.is_empty() {
        let definitions = git.run_or_empty(&[
            "grep",
            "-I",
            "-z",
            "-F",
            "-e",
            &patterns.table_prefix,
            head,
            "--",
        ])?;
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
                && patterns.matches("table-definition", line).any(|m| {
                    m.name("table")
                        .is_some_and(|t| cutoffs.contains(t.as_str()))
                })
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
                let hits = scan_file(path, &source, &parsed, tree.root_node(), patterns)?;
                if hits.iter().any(|h| {
                    h.pattern == "created-at-now"
                        && h.table.as_ref().is_some_and(|t| cutoffs.contains(t))
                }) {
                    files.insert(
                        path.to_owned(),
                        File {
                            parsed: Rc::new(parsed),
                            hits,
                        },
                    );
                }
            }
        }
    }
    let groups = groups(git, head, &files)?;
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
            "ledger-insert"
            | "transactional-ledger"
            | "independent-ledger"
            | "ledger-without-fallback" => h.table.as_ref().is_some_and(|t| ledgers.contains(t)),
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
                        i.pattern == "ledger-insert" && h.symbol.is_some() && h.symbol == i.symbol
                    })
            })
            .cloned()
            .collect();
        file.hits.extend(writers.into_iter().map(|mut h| {
            h.pattern = "writer-transaction".to_owned();
            h
        }));
    }
    let mut evidence: Vec<_> = files.into_values().flat_map(|f| f.hits).collect();
    evidence.sort_unstable();
    evidence.dedup();
    let mut detections: Vec<_> = evidence
        .iter()
        .filter_map(|h| {
            let mut h = h.clone();
            match h.pattern.as_str() {
                "balance-add"
                | "pending-read"
                | "unlocked-settle"
                | "writer-transaction"
                | "same-settle-tx"
                | "separate-settle-tx"
                | "settle-tx-unknown"
                | "unlocked-rmw"
                | "lock-without-timeout"
                | "independent-ledger"
                | "ledger-without-fallback" => {
                    return None;
                }
                "cron-job" | "effect-retry" => h.pattern = "cron-retry".to_owned(),
                _ => {}
            }
            Some(h)
        })
        .collect();
    detections.sort_unstable();
    detections.dedup_by(|a, b| a.pattern == b.pattern && a.cite == b.cite && a.table == b.table);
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
    let mut anchors = BTreeMap::new();
    for (i, &path) in paths.iter().enumerate() {
        for h in &files[path].hits {
            if matches!(
                h.pattern.as_str(),
                "row-lock" | "rmw-progress" | "status-settle"
            ) && let Some(table) = &h.table
            {
                anchors.entry(table).or_insert(i);
            }
        }
    }
    let mut scope = None;
    for (i, &path) in paths.iter().enumerate() {
        let file = &files[path];
        for h in &file.hits {
            if let Some(j) = h.table.as_ref().and_then(|table| anchors.get(table)) {
                connect(i, *j);
            }
        }
        if file.hits.iter().any(|h| h.pattern == "cron-job") {
            if scope.is_none() {
                let loaded = Scope::load(git, head)?;
                for (path, file) in files {
                    loaded.remember_parsed(path, Rc::clone(&file.parsed));
                }
                scope = Some(loaded);
            }
            let scope = scope.as_ref().context("loading import scope")?;
            let parsed = &file.parsed;
            let refs: Vec<_> = parsed
                .identifiers
                .iter()
                .filter_map(|r| match &r.role {
                    Role::Name => {
                        let import = parsed.import_from.get(&r.name)?;
                        Some((r, import.name.as_deref()?))
                    }
                    Role::Member(alias)
                        if parsed
                            .import_from
                            .get(alias)
                            .is_some_and(|i| i.name.is_none()) =>
                    {
                        Some((r, r.name.as_str()))
                    }
                    _ => None,
                })
                .collect();
            for (j, &other) in paths.iter().enumerate().filter(|(j, _)| *j != i) {
                if files[other].parsed.symbols.iter().any(|s| {
                    refs.iter().any(|(r, name)| {
                        *name == s.ident && scope.reaches(path, parsed, r, other, s)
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
