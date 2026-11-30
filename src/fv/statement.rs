//! SQL call chains and process order recovered from committed syntax.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use anyhow::Result;
use regex::Regex;
use serde::Serialize;
use tree_sitter::Node;

use crate::git::Git;
use crate::scope::Scope;
use crate::symbols::{Parsed, Role};

use super::Cite;
use super::detect::{self, File, inner_call, method, outer_call};

#[derive(Clone, Debug, Serialize)]
pub(super) struct Source {
    #[serde(flatten)]
    pub cite: Cite,
    pub end: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Statement {
    #[serde(flatten)]
    pub source: Source,
    pub first_line: String,
    pub table: String,
    pub operation: String,
    pub kind: &'static str,
    pub lock: Option<Lock>,
    pub recheck: Option<Cite>,
    pub set: BTreeSet<String>,
    pub returning: bool,
    pub transaction: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Statement>,
    #[serde(skip)]
    pub byte: usize,
    #[serde(skip)]
    pub symbol: Option<usize>,
    #[serde(skip)]
    pub balance_add: bool,
    #[serde(skip)]
    pub cutoff: BTreeSet<(String, String)>,
    #[serde(skip)]
    pub status_flip: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Lock {
    pub mode: String,
    #[serde(rename = "skipLocked")]
    pub skip_locked: bool,
    #[serde(flatten)]
    pub cite: Cite,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Transaction {
    pub id: String,
    #[serde(flatten)]
    pub source: Source,
    pub timeouts: Vec<Cite>,
    #[serde(skip)]
    pub span: Range<usize>,
    #[serde(skip)]
    pub scoped: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Timestamp {
    #[serde(flatten)]
    pub cite: Cite,
    pub table: String,
    pub column: String,
    pub visibility: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Step {
    pub statement: usize,
    pub transaction: Option<String>,
    /// A scoped transaction helper that joined `transaction` (its lock timeout applies).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// In a planned process: the number (`root#n`) of the step's first statement.
    #[serde(skip)]
    pub number: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Process {
    #[serde(flatten)]
    pub source: Source,
    pub copies: u32,
    pub retries: u32,
    pub steps: Vec<Step>,
}

#[derive(Default)]
pub(super) struct Syntax {
    pub statements: Vec<Statement>,
    pub calls: BTreeMap<usize, usize>,
    pub schedules: BTreeMap<usize, u32>,
    pub transactions: Vec<Transaction>,
    pub timestamps: Vec<Timestamp>,
}

fn nodes(root: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let mut pending = vec![root];
    std::iter::from_fn(move || {
        let node = pending.pop()?;
        let children: Vec<_> = node.named_children(&mut node.walk()).collect();
        pending.extend(children.into_iter().rev());
        Some(node)
    })
}

fn field<'a>(node: Node<'_>, name: &str, source: &'a str) -> Option<&'a str> {
    Some(&source[node.child_by_field_name(name)?.byte_range()])
}

fn chain(call: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(Some(call), |&node| outer_call(node))
}

fn args(call: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    call.child_by_field_name("arguments")
        .into_iter()
        .flat_map(|args| args.named_children(&mut args.walk()).collect::<Vec<_>>())
        .filter(|n| n.kind() != "comment")
}

fn arg(call: Node<'_>) -> Option<Node<'_>> {
    args(call).next()
}

struct Query<'tree> {
    call: Node<'tree>,
    final_call: Node<'tree>,
    with: Option<Node<'tree>>,
    statement: Statement,
}

pub(super) fn scan(
    root: Node<'_>,
    source: &str,
    masked: &str,
    path: &str,
    parsed: &Parsed,
    transactions: Vec<Transaction>,
    patterns: &detect::Patterns,
) -> Syntax {
    let cite = |node: Node<'_>| Cite {
        path: path.to_owned(),
        line: node.start_position().row + 1,
        symbol: enclosing(parsed, node.start_byte())
            .map_or_else(String::new, |i| parsed.symbols[i].name.clone()),
    };
    let mut syntax = Syntax {
        transactions,
        ..Syntax::default()
    };
    let (recheck, skip_locked, cutoff, retry) = statement_patterns();
    let mut queries = Vec::new();
    let mut definitions = Vec::new();
    // Same-file helpers a predicate may call, such as `where(isPending({ cutoff }))`.
    let helpers: BTreeMap<&str, &str> = nodes(root)
        .filter(|n| matches!(n.kind(), "variable_declarator" | "function_declaration"))
        .filter_map(|n| {
            let body = n
                .child_by_field_name("value")
                .or_else(|| n.child_by_field_name("body"))?;
            Some((field(n, "name", source)?, &masked[body.byte_range()]))
        })
        .collect();
    let mut cte_bodies = Vec::new();
    for node in nodes(root) {
        if matches!(node.kind(), "variable_declarator" | "function_declaration")
            && let Some(name) = field(node, "name", source)
        {
            definitions.push((name, node));
        }
        if node.kind() != "call_expression" {
            continue;
        }
        if let Some(callee) = node.child_by_field_name("function") {
            let name = callee.child_by_field_name("property").unwrap_or(callee);
            if matches!(name.kind(), "identifier" | "property_identifier") {
                syntax.calls.insert(name.start_byte(), node.end_byte());
            }
        }
        if node
            .child_by_field_name("function")
            .is_some_and(|f| &source[f.byte_range()] == "cronJob")
            && let Some(symbol) = enclosing(parsed, node.start_byte())
        {
            let decl = &masked[parsed.symbols[symbol].bytes.clone()];
            // A scheduler may take a function reference or a callback.
            for arg in args(node).filter(|n| n.kind() == "identifier") {
                syntax.calls.insert(arg.start_byte(), node.end_byte());
            }
            syntax.schedules.insert(
                symbol,
                retry
                    .captures(decl)
                    .map_or(0, |m| u32::from(m[1].bytes().any(|b| b != b'0'))),
            );
        }
        let operation = method(node, source);
        if operation == Some("as")
            && inner_call(node).is_some_and(|n| method(n, source) == Some("$with"))
        {
            cte_bodies.extend(args(node));
        }
        let Some((operation, table)) = (match operation {
            Some("select" | "selectDistinct" | "selectDistinctOn") => chain(node)
                .find(|&n| method(n, source) == Some("from"))
                .and_then(arg)
                .map(|table| ("select", table)),
            Some(op @ ("update" | "insert" | "delete")) => arg(node).map(|t| (op, t)),
            _ => None,
        }) else {
            continue;
        };
        let table = match table.kind() {
            "identifier" => &source[table.byte_range()],
            "member_expression" => field(table, "property", source).unwrap_or_default(),
            _ => continue,
        };
        let final_call = chain(node).last().unwrap_or(node);
        let with = inner_call(node).filter(|&n| method(n, source) == Some("with"));
        let mut lock = None;
        let mut guard = None;
        let mut set = BTreeSet::new();
        let mut status_flip = false;
        let mut balance_add = false;
        let mut returning = false;
        let mut cutoffs = BTreeSet::new();
        for call in chain(node) {
            match method(call, source) {
                Some("for") if operation == "select" => {
                    if let Some(mode) =
                        arg(call).map(|n| source[n.byte_range()].trim_matches(['\'', '"']))
                        && matches!(mode, "update" | "no key update")
                    {
                        lock = Some(Lock {
                            mode: mode.to_owned(),
                            skip_locked: skip_locked.is_match(&masked[call.byte_range()]),
                            cite: method_cite(call, cite(call)),
                        });
                    }
                }
                Some("where") => {
                    let predicate = &masked[call.byte_range()];
                    if operation == "update" && recheck.is_match(predicate) {
                        guard = Some(method_cite(call, cite(call)));
                    }
                    if operation == "select" {
                        let called = helper_call()
                            .captures_iter(predicate)
                            .filter_map(|m| helpers.get(&m[1]).copied());
                        for text in std::iter::once(predicate).chain(called) {
                            cutoffs.extend(
                                cutoff
                                    .captures_iter(text)
                                    .map(|m| (m[1].to_owned(), m[2].to_owned())),
                            );
                        }
                    }
                }
                Some("set") if operation == "update" => {
                    if let Some(object) = arg(call).filter(|n| n.kind() == "object") {
                        for pair in object.named_children(&mut object.walk()) {
                            let key = field(pair, "key", source).or_else(|| {
                                (pair.kind() == "shorthand_property_identifier")
                                    .then(|| &source[pair.byte_range()])
                            });
                            if let Some(key) = key {
                                let key = key.trim_matches(['\'', '"']);
                                set.insert(key.to_owned());
                                status_flip |= key == "status"
                                    && field(pair, "value", source).is_none_or(|v| {
                                        !matches!(v.trim(), "'pending'" | "\"pending\"")
                                    });
                            }
                        }
                    }
                    balance_add = patterns
                        .matches("balance-add", &masked[call.byte_range()])
                        .next()
                        .is_some();
                }
                Some("returning") => returning = true,
                _ => {}
            }
        }
        let start = cite(node);
        queries.push(Query {
            call: node,
            final_call,
            with,
            statement: Statement {
                source: Source {
                    cite: start,
                    end: final_call.end_position().row + 1,
                },
                first_line: source[node.byte_range()]
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                table: table.to_owned(),
                operation: operation.to_owned(),
                kind: if operation == "select" {
                    "read"
                } else {
                    "write"
                },
                lock,
                recheck: guard,
                set,
                returning,
                transaction: transaction_at(&syntax.transactions, node.start_byte())
                    .map(|tx| tx.id.clone()),
                parts: Vec::new(),
                byte: node.start_byte(),
                symbol: enclosing(parsed, node.start_byte()),
                balance_add,
                cutoff: cutoffs,
                status_flip,
            },
        });
    }
    // CTE definitions build queries. Only the final WITH call executes them.
    let mut definitions_only = BTreeSet::new();
    let parts = |expr, found: &mut BTreeSet<usize>| {
        cte_parts(
            expr,
            &definitions,
            &queries,
            source,
            &mut BTreeSet::new(),
            found,
        );
    };
    for body in cte_bodies {
        parts(body, &mut definitions_only);
    }
    let mut subqueries = BTreeSet::new();
    for query in &queries {
        let mut statement = query.statement.clone();
        if let Some(with) = query.with {
            let mut ids = BTreeSet::new();
            for arg in args(with) {
                parts(arg, &mut ids);
            }
            for id in ids {
                let mut part = queries[id].statement.clone();
                part.transaction.clone_from(&statement.transaction);
                statement.parts.push(part);
                definitions_only.insert(id);
            }
        }
        // A query inside this one's call chain (a subquery in `where` or `select`) runs as
        // part of this SQL statement.
        let range = query.final_call.byte_range();
        for (id, inner) in queries.iter().enumerate() {
            let inner_range = inner.call.byte_range();
            if !std::ptr::eq(inner, query)
                && range.start <= inner_range.start
                && inner_range.end <= range.end
                && inner_range != range
                && !definitions_only.contains(&id)
                // The smallest enclosing query owns it.
                && !queries.iter().any(|other| {
                    let o = other.final_call.byte_range();
                    !std::ptr::eq(other, query)
                        && !std::ptr::eq(other, inner)
                        && range.start <= o.start
                        && o.end <= range.end
                        && o != range
                        && o.start <= inner_range.start
                        && inner_range.end <= o.end
                })
            {
                let mut part = inner.statement.clone();
                part.transaction.clone_from(&statement.transaction);
                statement.parts.push(part);
                subqueries.insert(id);
            }
        }
        syntax.statements.push(statement);
    }
    definitions_only.extend(subqueries);
    let mut index = 0;
    syntax.statements.retain(|_| {
        let keep = !definitions_only.contains(&index);
        index += 1;
        keep
    });
    syntax.statements.sort_by_key(|s| (s.byte, s.source.end));
    syntax
}

fn helper_call() -> &'static Regex {
    static CALL: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    CALL.get_or_init(|| Regex::new(r"\b([A-Za-z_$][\w$]*)\s*\(").expect("valid call pattern"))
}

fn statement_patterns() -> &'static (Regex, Regex, Regex, Regex) {
    static PATTERNS: std::sync::OnceLock<(Regex, Regex, Regex, Regex)> = std::sync::OnceLock::new();
    PATTERNS.get_or_init(|| {
        let re = |s| Regex::new(s).expect("valid SQL syntax pattern");
        (
            re(r#"\b(?:eq\s*\(\s*(?:[\w$.]+\.)?status\s*,\s*['"][^'"]+['"]|(?:[\w$.]+\.)?\bstatus\s*=\s*['"][^'"]+['"])"#),
            re(r"\bskipLocked\s*:\s*true\b"),
            re(r"\b(?:lt|lte)\s*\(\s*([\w$]+)\s*\.\s*([\w$]+)\s*,"),
            re(r"\bEffect\s*\.\s*retry\s*\(\s*\{[^}]*\btimes\s*:\s*([0-9]+)\b"),
        )
    })
}

fn method_cite(call: Node<'_>, mut cite: Cite) -> Cite {
    if let Some(p) = call
        .child_by_field_name("function")
        .and_then(|f| f.child_by_field_name("property"))
    {
        cite.line = p.start_position().row + 1;
    }
    cite
}

fn cte_parts(
    expr: Node<'_>,
    definitions: &[(&str, Node<'_>)],
    queries: &[Query<'_>],
    source: &str,
    visited: &mut BTreeSet<usize>,
    found: &mut BTreeSet<usize>,
) {
    if !visited.insert(expr.id()) {
        return;
    }
    for node in nodes(expr) {
        if let Some((i, _)) = queries
            .iter()
            .enumerate()
            .find(|(_, q)| q.final_call == node || q.call == node)
        {
            found.insert(i);
        }
        let reference = match node.kind() {
            "identifier" => Some(node),
            "call_expression" => node
                .child_by_field_name("function")
                .filter(|n| n.kind() == "identifier"),
            _ => None,
        };
        if let Some(reference) = reference {
            let at = reference.start_byte();
            let name = &source[reference.byte_range()];
            // Resolve the nearest declaration whose lexical block contains the use.
            if let Some((_, declaration)) = definitions
                .iter()
                .filter(|(key, _)| *key == name)
                .filter_map(|entry @ (_, decl)| {
                    let scope = std::iter::successors(decl.parent(), |n| n.parent())
                        .find(|n| matches!(n.kind(), "statement_block" | "program"))?;
                    scope.byte_range().contains(&at).then_some((
                        scope.byte_range().len(),
                        std::cmp::Reverse(decl.start_byte()),
                        entry,
                    ))
                })
                .min_by_key(|(scope, byte, _)| (*scope, *byte))
                .map(|(_, _, entry)| entry)
                && let Some(value) = declaration
                    .child_by_field_name("value")
                    .or_else(|| declaration.child_by_field_name("body"))
            {
                cte_parts(value, definitions, queries, source, visited, found);
            }
        }
    }
}

pub(super) fn enclosing(parsed: &Parsed, byte: usize) -> Option<usize> {
    // Symbols are collected children first.
    parsed.symbols.iter().rposition(|s| s.bytes.contains(&byte))
}

pub(super) fn transaction_at(transactions: &[Transaction], byte: usize) -> Option<&Transaction> {
    transactions
        .iter()
        .filter(|tx| tx.span.contains(&byte))
        .min_by_key(|tx| (tx.scoped, tx.span.len()))
}

impl Statement {
    pub fn all(&self) -> impl Iterator<Item = &Self> {
        std::iter::once(self).chain(&self.parts)
    }

    pub fn touches(&self, tables: &BTreeSet<String>) -> bool {
        self.all().any(|s| tables.contains(&s.table))
    }
}

type Symbol = (usize, usize);

struct ProcessOrder<'a> {
    statements: &'a [Statement],
    events: BTreeMap<Symbol, Vec<(usize, Event)>>,
    /// Transactions that run inside the caller's transaction when there is one.
    scoped: BTreeSet<String>,
    /// Invocations inlined so far: numbers transaction instances.
    calls: std::cell::Cell<usize>,
}

enum Event {
    Query(usize),
    Call(Symbol, Option<String>),
}

impl ProcessOrder<'_> {
    /// `inherited`: the transaction the caller runs in. `scope`: a scoped helper that joined it.
    fn inline(
        &self,
        symbol: Symbol,
        inherited: Option<&str>,
        scope: Option<&str>,
        active: &mut BTreeSet<Symbol>,
        steps: &mut Vec<Step>,
    ) {
        if !active.insert(symbol) {
            return;
        }
        // Each invocation that opens its own transaction opens a new one: `id@n`.
        let call = self.calls.get();
        self.calls.set(call + 1);
        // A scoped helper joins the transaction it is called in; else it opens its own.
        let join = |own: Option<&str>| -> (Option<String>, Option<String>) {
            match own {
                Some(t) if self.scoped.contains(t) && inherited.is_some() => {
                    (inherited.map(str::to_owned), Some(t.to_owned()))
                }
                Some(t) => (Some(format!("{t}@{call}")), scope.map(str::to_owned)),
                None => (inherited.map(str::to_owned), scope.map(str::to_owned)),
            }
        };
        if let Some(events) = self.events.get(&symbol) {
            for (_, event) in events {
                match event {
                    Event::Query(statement) => {
                        let (transaction, scope) =
                            join(self.statements[*statement].transaction.as_deref());
                        steps.push(Step {
                            statement: *statement,
                            transaction,
                            scope,
                            number: 0,
                        });
                    }
                    Event::Call(callee, transaction) => {
                        let (tx, scope) = join(transaction.as_deref());
                        self.inline(*callee, tx.as_deref(), scope.as_deref(), active, steps);
                    }
                }
            }
        }
        active.remove(&symbol);
    }
}

pub(super) fn processes(
    git: &Git,
    head: &str,
    files: &[(&str, &File)],
    statements: &[Statement],
    tables: &BTreeSet<String>,
) -> Result<Vec<Process>> {
    let scoped = files
        .iter()
        .flat_map(|(_, f)| &f.syntax.transactions)
        .filter(|t| t.scoped)
        .map(|t| t.id.clone())
        .collect();
    let mut order = ProcessOrder {
        statements,
        events: BTreeMap::new(),
        scoped,
        calls: std::cell::Cell::new(0),
    };
    let mut called = BTreeSet::new();
    let paths: BTreeMap<_, _> = files
        .iter()
        .enumerate()
        .map(|(i, (p, _))| (*p, i))
        .collect();
    for (i, st) in statements.iter().enumerate() {
        if let Some(sym) = st.symbol {
            order
                .events
                .entry((paths[st.source.cite.path.as_str()], sym))
                .or_default()
                .push((st.byte, Event::Query(i)));
        }
    }
    if order.events.is_empty() {
        return Ok(Vec::new());
    }
    let scope = Scope::load(git, head)?;
    for (path, file) in files {
        scope.remember_parsed(path, file.parsed.clone());
    }
    let mut definitions = BTreeMap::<_, Vec<_>>::new();
    for (i, (_, file)) in files.iter().enumerate() {
        for (j, symbol) in file.parsed.symbols.iter().enumerate() {
            if enclosing(&file.parsed, symbol.bytes.start) == Some(j) {
                definitions
                    .entry(symbol.ident.as_str())
                    .or_default()
                    .push((i, j));
            }
        }
    }
    for (i, (path, file)) in files.iter().enumerate() {
        for reference in &file.parsed.identifiers {
            let Some(&end) = file.syntax.calls.get(&reference.byte) else {
                continue;
            };
            let Some(caller) = enclosing(&file.parsed, reference.byte) else {
                continue;
            };
            let alias = match &reference.role {
                Role::Name => file
                    .parsed
                    .import_from
                    .get(&reference.name)
                    .and_then(|i| i.name.as_deref()),
                _ => None,
            };
            let name = alias.unwrap_or(&reference.name);
            let Some(candidates) = definitions.get(name) else {
                continue;
            };
            for &(target, callee) in candidates {
                if (i, caller) == (target, callee) {
                    continue;
                }
                let (other, decl) = files[target];
                if !scope.reaches(
                    path,
                    &file.parsed,
                    reference,
                    other,
                    &decl.parsed.symbols[callee],
                ) {
                    continue;
                }
                let tx =
                    transaction_at(&file.syntax.transactions, reference.byte).map(|t| t.id.clone());
                // Arguments run before a call, including a nested call on the same line.
                order
                    .events
                    .entry((i, caller))
                    .or_default()
                    .push((end, Event::Call((target, callee), tx)));
                called.insert((target, callee));
                break;
            }
        }
    }
    for events in order.events.values_mut() {
        events.sort_by_key(|(at, _)| *at);
    }
    let mut candidates = Vec::new();
    let mut covered = BTreeSet::new();
    // Visit roots first. A recursive component without a root gets one entry point.
    for key in order
        .events
        .keys()
        .filter(|k| !called.contains(k))
        .chain(order.events.keys())
    {
        if called.contains(key)
            && order.events[key].iter().all(|(_, event)| match event {
                Event::Query(i) => covered.contains(i),
                Event::Call(..) => true,
            })
        {
            continue;
        }
        if candidates.iter().any(|(k, _, _)| k == key) {
            continue;
        }
        let (i, j) = *key;
        let (path, file) = files[i];
        let symbol = &file.parsed.symbols[j];
        let mut steps = Vec::new();
        order.inline(*key, None, None, &mut BTreeSet::new(), &mut steps);
        let score = steps
            .iter()
            .filter(|step| statements[step.statement].touches(tables))
            .count();
        if score == 0 {
            continue;
        }
        covered.extend(steps.iter().map(|s| s.statement));
        candidates.push((
            *key,
            score,
            Process {
                source: Source {
                    cite: Cite {
                        path: path.to_owned(),
                        line: symbol.start,
                        symbol: symbol.name.clone(),
                    },
                    end: symbol.end,
                },
                copies: 2,
                retries: file.syntax.schedules.get(&j).copied().unwrap_or_default(),
                steps,
            },
        ));
    }
    let mut all: Vec<_> = candidates.into_iter().map(|(_, _, p)| p).collect();
    all.sort_by(|a, b| a.source.cite.cmp(&b.source.cite));
    Ok(all)
}
