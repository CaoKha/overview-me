//! The facts the agent writes about the code (`facts.json`): each process with its statements on
//! shared state in code order, its transactions and the clock columns a cutoff reads. The CLI
//! checks every citation against the code at head and works out which statements the PR changed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::facts::HeadChanges;
use crate::git::Git;
use crate::map::read_json;

use super::Cite;

/// `facts.json`: what the agent read in the code, checked by `fv extract` against head.
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "FV facts")]
pub(super) struct Facts {
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    pub base: String,
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    pub head: String,
    /// Every process that runs a changed statement on shared state, and every process that
    /// writes or locks what those statements touch.
    pub processes: Vec<FactProcess>,
    #[serde(default)]
    pub transactions: Vec<Transaction>,
    /// Columns stamped with the time, listed only when a cutoff on them matters.
    #[serde(default)]
    pub timestamps: Vec<Timestamp>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct FactProcess {
    /// The function a run starts in, as an identifier (letters, digits, `_`): `settleJob`.
    pub root: String,
    pub path: String,
    /// First line of the root function.
    pub line: usize,
    /// Last line of the root function, inclusive.
    pub end: usize,
    pub start: Start,
    /// Two runs can overlap: two requests to one handler, a job whose next run (or retry)
    /// starts before the last one commits.
    pub concurrent: bool,
    /// How many times a failed run starts again from its first statement.
    #[serde(default)]
    pub retries: u32,
    /// Its statements on shared state, in the order a run executes them.
    pub statements: Vec<Statement>,
}

/// What starts a process.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(super) enum Start {
    Request,
    Job,
    Event,
}

impl fmt::Display for Start {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Request => "request",
            Self::Job => "job",
            Self::Event => "event",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(super) enum Operation {
    Read,
    Insert,
    Update,
    Delete,
}

impl Operation {
    pub fn writes(self) -> bool {
        self != Self::Read
    }
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Read => "read",
            Self::Insert => "insert",
            Self::Update => "update",
            Self::Delete => "delete",
        })
    }
}

/// One statement on shared state. `path`, `line` and `symbol` (the function it is in) cite it.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Statement {
    /// `root#k`: the process root and the statement's place in it, from 1.
    pub id: String,
    #[serde(flatten)]
    pub cite: Cite,
    /// Last line, inclusive.
    pub end: usize,
    /// Lines `line` to `end` at head, copied exactly (indentation and blank lines may differ).
    pub code: String,
    /// The table, or other shared store, it reads or writes, without quotes, backslashes or control
    /// characters.
    #[schemars(pattern(r#"^[^"\\\u0000-\u001f\u007f-\u009f]+$"#))]
    pub table: String,
    pub operation: Operation,
    /// A lock the code takes explicitly, such as `for update`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<Lock>,
    /// A condition the write checks again, such as `status = 'pending'`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recheck: Option<Recheck>,
    /// The id of the transaction it runs in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transaction: Option<String>,
    /// Whether the PR changed one of its lines: the CLI sets it from the diff.
    #[serde(skip_deserializing, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// In a planned step: the step's other statements.
    #[serde(skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Statement>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Lock {
    /// How the code locks, in its own words: `for update`.
    pub mode: String,
    /// Rows another transaction holds are skipped instead of waited for.
    #[serde(default, rename = "skipLocked")]
    pub skip_locked: bool,
    #[serde(flatten)]
    pub cite: Cite,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Recheck {
    /// The condition, in the code's words.
    pub condition: String,
    #[serde(flatten)]
    pub cite: Cite,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Transaction {
    /// Statements name it in `transaction`. A helper that opens a transaction and runs twice in
    /// one process is two transactions.
    pub id: String,
    /// Where it begins.
    #[serde(flatten)]
    pub cite: Cite,
    /// Where the code makes a lock wait give up, failing the transaction.
    #[serde(
        default,
        rename = "lockTimeout",
        skip_serializing_if = "Option::is_none"
    )]
    pub lock_timeout: Option<Cite>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Timestamp {
    /// Where the column gets its time.
    #[serde(flatten)]
    pub cite: Cite,
    pub table: String,
    pub column: String,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Step {
    pub statement: usize,
    pub transaction: Option<String>,
    /// The `k` of the step's first statement id `root#k`.
    #[serde(skip)]
    pub number: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Process {
    /// The root function; `symbol` is the root.
    #[serde(flatten)]
    pub cite: Cite,
    pub end: usize,
    pub start: Start,
    #[serde(skip)]
    pub concurrent: bool,
    pub copies: u32,
    pub retries: u32,
    pub steps: Vec<Step>,
}

impl Statement {
    pub fn all(&self) -> impl Iterator<Item = &Self> {
        std::iter::once(self).chain(&self.parts)
    }
}

/// The checked facts: every statement once, processes pointing into them.
pub(super) struct Loaded {
    pub statements: Vec<Statement>,
    pub processes: Vec<Process>,
    pub transactions: Vec<Transaction>,
    pub timestamps: Vec<Timestamp>,
}

/// Reads `facts.json`, checks it against the code at `head`, and marks the statements the PR
/// changed (their lines overlap a hunk of `base...head`).
///
/// # Errors
/// When the file does not parse, or with every citation that does not hold.
pub(super) fn load(git: &Git, path: &Path, base: &str, head: &str) -> Result<Loaded> {
    let facts: Facts = read_json(path)?;
    let problems = check(git, &facts, base, head);
    if !problems.is_empty() {
        bail!(
            "{}: fix these, then rerun fv extract:\n- {}",
            path.display(),
            problems.join("\n- ")
        );
    }
    let changes = crate::facts::changed_head_lines(git, &git.merge_base(base, head)?, head)?;
    Ok(into_loaded(facts, &changes))
}

fn into_loaded(facts: Facts, changes: &HeadChanges) -> Loaded {
    let mut statements = Vec::new();
    let mut processes = Vec::new();
    for p in facts.processes {
        let mut steps = Vec::new();
        for (k, mut s) in p.statements.into_iter().enumerate() {
            s.changed = changes.changed(&s.cite.path, s.cite.line, s.end);
            steps.push(Step {
                statement: statements.len(),
                transaction: s.transaction.clone(),
                number: k + 1,
            });
            statements.push(s);
        }
        processes.push(Process {
            cite: Cite {
                path: p.path,
                line: p.line,
                symbol: p.root,
            },
            end: p.end,
            start: p.start,
            concurrent: p.concurrent,
            copies: 1,
            retries: p.retries,
            steps,
        });
    }
    Loaded {
        statements,
        processes,
        transactions: facts.transactions,
        timestamps: facts.timestamps,
    }
}

/// Every way the facts do not hold at head.
fn check(git: &Git, facts: &Facts, base: &str, head: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if facts.base != base || facts.head != head {
        problems.push(format!(
            "it describes {}...{}, not {base}...{head}",
            facts.base, facts.head
        ));
    }
    let mut files: BTreeMap<String, Option<Vec<String>>> = BTreeMap::new();
    // Lines `a..=b` of `path` at head, or why they are not there.
    let mut exists = |path: &str, a: usize, b: usize| -> Result<Vec<String>, String> {
        let text = files.entry(path.to_owned()).or_insert_with(|| {
            git.show(head, path)
                .map(|s| s.lines().map(str::to_owned).collect())
        });
        let Some(text) = text else {
            return Err(format!("{path} is not a file at head"));
        };
        if a == 0 || b < a || b > text.len() {
            return Err(format!(
                "lines {a}-{b} are not in {path} ({} lines at head)",
                text.len()
            ));
        }
        Ok(text[a - 1..b].to_vec())
    };
    let tx_ids: BTreeSet<&str> = facts.transactions.iter().map(|t| t.id.as_str()).collect();
    let mut roots = BTreeSet::new();
    for p in &facts.processes {
        if p.root.is_empty() || super::skeleton::ident(&p.root) != p.root {
            problems.push(format!(
                "process {:?}: root must be an identifier (letters, digits, _)",
                p.root
            ));
        }
        if !roots.insert(p.root.as_str()) {
            problems.push(format!("process {} is listed twice", p.root));
        }
        if let Err(e) = exists(&p.path, p.line, p.end) {
            problems.push(format!("process {}: {e}", p.root));
        }
        if p.statements.is_empty() {
            problems.push(format!("process {} has no statements", p.root));
        }
        for (k, s) in p.statements.iter().enumerate() {
            let id = format!("{}#{}", p.root, k + 1);
            if s.id != id {
                problems.push(format!(
                    "statement {} is the {}th of {}: its id must be {id}",
                    s.id,
                    k + 1,
                    p.root
                ));
            }
            let what = format!("statement {id}");
            match exists(&s.cite.path, s.cite.line, s.end) {
                Err(e) => problems.push(format!("{what}: {e}")),
                Ok(at_head) => {
                    let want = normalized(s.code.lines());
                    if want.is_empty() || want != normalized(at_head.iter().map(String::as_str)) {
                        problems.push(format!(
                            "{what}: its code is not lines {}-{} of {} at head; copy them exactly",
                            s.cite.line, s.end, s.cite.path
                        ));
                    }
                }
            }
            if s.table.trim().is_empty() {
                problems.push(format!("{what}: table is empty"));
            }
            if s.table
                .contains(|c: char| c == '"' || c == '\\' || c.is_control())
            {
                problems.push(format!(
                    "{what}: table must not hold \", \\ or a control character"
                ));
            }
            if let Some(tx) = &s.transaction
                && !tx_ids.contains(tx.as_str())
            {
                problems.push(format!("{what}: transaction {tx} is not listed"));
            }
            let within =
                |c: &Cite| c.path == s.cite.path && (s.cite.line..=s.end).contains(&c.line);
            if s.lock.as_ref().is_some_and(|l| !within(&l.cite)) {
                problems.push(format!("{what}: its lock must cite one of its own lines"));
            }
            if let Some(r) = &s.recheck {
                if !within(&r.cite) {
                    problems.push(format!(
                        "{what}: its recheck must cite one of its own lines"
                    ));
                }
                if r.condition.trim().is_empty() {
                    problems.push(format!("{what}: its recheck needs a condition"));
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    for t in &facts.transactions {
        if !seen.insert(t.id.as_str()) {
            problems.push(format!("transaction {} is listed twice", t.id));
        }
        if let Err(e) = exists(&t.cite.path, t.cite.line, t.cite.line) {
            problems.push(format!("transaction {}: {e}", t.id));
        }
        if let Some(c) = &t.lock_timeout
            && let Err(e) = exists(&c.path, c.line, c.line)
        {
            problems.push(format!("transaction {} lock timeout: {e}", t.id));
        }
    }
    for t in &facts.timestamps {
        if let Err(e) = exists(&t.cite.path, t.cite.line, t.cite.line) {
            problems.push(format!("timestamp {}.{}: {e}", t.table, t.column));
        }
    }
    problems
}

/// Moves every citation of a previous head's facts to where its line is at the new head. A line
/// the diff changed keeps its number; the check against head then shows it.
pub(super) fn carry(facts: &mut Facts, changes: &HeadChanges) {
    let at = |c: &mut Cite| {
        changes.carry(&mut c.path, &mut c.line);
    };
    let span = |c: &mut Cite, end: &mut usize| {
        let mut path = c.path.clone();
        changes.carry(&mut path, end);
        changes.carry(&mut c.path, &mut c.line);
    };
    for p in &mut facts.processes {
        let mut cite = Cite {
            path: std::mem::take(&mut p.path),
            line: p.line,
            symbol: String::new(),
        };
        span(&mut cite, &mut p.end);
        (p.path, p.line) = (cite.path, cite.line);
        for s in &mut p.statements {
            span(&mut s.cite, &mut s.end);
            if let Some(l) = &mut s.lock {
                at(&mut l.cite);
            }
            if let Some(r) = &mut s.recheck {
                at(&mut r.cite);
            }
        }
    }
    for t in &mut facts.transactions {
        at(&mut t.cite);
        if let Some(c) = &mut t.lock_timeout {
            at(c);
        }
    }
    for t in &mut facts.timestamps {
        at(&mut t.cite);
    }
}

/// Lines trimmed, blank ones dropped: the code with its layout ignored.
fn normalized<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    lines.map(str::trim).filter(|l| !l.is_empty()).collect()
}
