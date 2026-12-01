//! The TLA+ skeleton of one group: processes, one action per SQL statement, transactions, locks
//! and guards come from the code. The model fills only the regions between `\* fill <id>:` and
//! `\* end <id>` lines.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::Serialize;

use super::statement::{Process, Statement, Transaction};
use super::{Cite, Kind};

pub(super) const FILL: &str = "\\* fill ";
pub(super) const END: &str = "\\* end ";
pub(super) const STALE: &str = "\\* stale:";

/// A guard the code has, as a BOOLEAN constant the mutations switch off.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Guard {
    pub name: String,
    pub kind: &'static str,
    #[serde(flatten)]
    pub cite: Cite,
}

/// One generated action and the code it stands for.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Action {
    pub name: String,
    /// The process the action belongs to, by its name in the spec.
    pub process: String,
    #[serde(flatten)]
    pub cite: Cite,
    /// Last cited line, inclusive.
    pub end: usize,
    /// The other statements merged into this step: path, first and last line.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<(String, usize, usize)>,
    /// What the step does, in words: "insert ledger, update referees".
    pub what: String,
    pub kind: ActionKind,
}

/// Which part of a transaction an action is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum ActionKind {
    Begin,
    Step,
    Commit,
}

/// A promise the model must state, from the kinds whose facts the group has.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Promise {
    pub name: String,
    pub severity: crate::findings::Severity,
    pub text: String,
    /// `None`: the CLI writes the formula. `Some`: the hint for the model's formula.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub property: bool,
}

pub(super) struct Skeleton {
    pub text: String,
    pub actions: Vec<Action>,
    pub guards: Vec<Guard>,
    pub promises: Vec<Promise>,
}

/// A TLA+ identifier from code text.
pub(super) fn ident(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if out.starts_with(|c: char| c.is_ascii_digit()) || out.is_empty() {
        out.insert(0, 'x');
    }
    out
}

fn quote(s: &str) -> String {
    format!("\"{s}\"")
}

/// Labels of one process, in order, with the action each one enables.
struct Label {
    name: String,
    kind: LabelKind,
    tx: Option<usize>,
    /// The step runs inside a scoped helper that sets its own lock timeout.
    scoped_timeout: bool,
}

enum LabelKind {
    Begin,
    Statement(usize),
    Commit,
}

/// Everything the generator needs about a group.
pub(super) struct Input<'a> {
    pub module: &'a str,
    pub head: &'a str,
    pub statements: &'a [Statement],
    pub transactions: &'a [Transaction],
    pub processes: &'a [Process],
    pub timestamps: bool,
    pub kinds: &'a [Kind],
    pub facts: &'a [&'static str],
    /// Write `Terminates` (the plan chose it and a transaction has a lock timeout).
    pub terminates: bool,
}

fn hole(out: &mut String, id: &str, hint: &str, indent: &str) {
    let _ = writeln!(out, "{indent}{FILL}{id}: {hint}");
    let _ = writeln!(out, "{indent}{END}{id}");
}

pub(super) fn generate(input: &Input) -> Skeleton {
    let mut out = String::new();
    let mut actions = Vec::new();
    let mut guards = Vec::new();
    // Transaction instances (`id@n`, one per invocation) and the transaction each instance runs.
    let instances: BTreeSet<&str> = input
        .processes
        .iter()
        .flat_map(|p| &p.steps)
        .filter_map(|s| s.transaction.as_deref())
        .collect();
    let tx_index: BTreeMap<&str, usize> =
        instances.iter().enumerate().map(|(i, t)| (*t, i)).collect();
    let base_of: Vec<usize> = instances
        .iter()
        .map(|inst| {
            let id = inst.split('@').next().unwrap_or(inst);
            input
                .transactions
                .iter()
                .position(|t| t.id == id)
                .unwrap_or_default()
        })
        .collect();

    // Labels per process, named after the root symbol and the statement's position.
    let names: Vec<String> = input.processes.iter().map(super::root_of).collect();
    let mut labels: Vec<Vec<Label>> = Vec::new();
    for (p, process) in input.processes.iter().enumerate() {
        let mut list = Vec::new();
        let mut open: Option<usize> = None;
        let mut runs = 0;
        for step in &process.steps {
            let tx = step
                .transaction
                .as_deref()
                .and_then(|t| tx_index.get(t).copied());
            if open.is_some() && open != tx {
                runs += 1;
                list.push(Label {
                    name: format!("{}_commit{runs}", names[p]),
                    kind: LabelKind::Commit,
                    tx: open,
                    scoped_timeout: false,
                });
            }
            if tx.is_some() && open != tx {
                list.push(Label {
                    name: format!("{}_begin{}", names[p], runs + 1),
                    kind: LabelKind::Begin,
                    tx,
                    scoped_timeout: false,
                });
            }
            open = tx;
            let s = &input.statements[step.statement];
            list.push(Label {
                // Named by the step's statements, not their positions, so a fill keeps its
                // statements when code is added elsewhere, and a step whose statements change
                // gets a new name instead of an old fill.
                name: if step.key.is_empty() {
                    format!("{}_{}{}", names[p], s.operation, ident(&s.table))
                } else {
                    format!("{}_{}", names[p], step.key)
                },
                kind: LabelKind::Statement(step.statement),
                tx,
                scoped_timeout: step.scope.as_deref().is_some_and(|id| {
                    input
                        .transactions
                        .iter()
                        .any(|t| t.id == id && !t.timeouts.is_empty())
                }),
            });
        }
        if open.is_some() {
            runs += 1;
            list.push(Label {
                name: format!("{}_commit{runs}", names[p]),
                kind: LabelKind::Commit,
                tx: open,
                scoped_timeout: false,
            });
        }
        labels.push(list);
    }
    // Names are TLA+ definitions and fill keys: no two alike across the module, generated ones
    // (`_effect`, `Lock_`, `Recheck_`, `Timeout_`, `_timeout`) included, whatever the code calls
    // its tables. A statement label any of whose names is taken gets `_x2`, `_x3`, ...
    let mut used: BTreeSet<String> = [
        "Init",
        "Next",
        "Spec",
        "TypeOK",
        "Procs",
        "Retries",
        "Start",
        "LockTables",
        "MaxClock",
        "Free",
        "Release",
        "Waiting",
        "StateVars",
        "StateInit",
        "StateTypeOK",
        "Terminates",
        "Tick",
        "vars",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let derived = |name: &str| {
        [
            name.to_owned(),
            format!("{name}_effect"),
            format!("{name}_timeout"),
            format!("Lock_{name}"),
            format!("Recheck_{name}"),
            format!("Timeout_{name}"),
        ]
    };
    for (p, list) in labels.iter().enumerate() {
        used.insert(format!("{}_undo", names[p]));
        used.insert(format!("{}_fail", names[p]));
        for label in list
            .iter()
            .filter(|l| !matches!(l.kind, LabelKind::Statement(_)))
        {
            // A begin or commit has an effect and a timeout too: reserve all of its names.
            used.extend(derived(&label.name));
        }
    }
    for list in &mut labels {
        for label in list
            .iter_mut()
            .filter(|l| matches!(l.kind, LabelKind::Statement(_)))
        {
            let base = label.name.clone();
            let mut n = 1;
            while derived(&label.name).iter().any(|d| used.contains(d)) {
                n += 1;
                label.name = format!("{base}_x{n}");
            }
            used.extend(derived(&label.name));
        }
    }

    // Guards: locks and rechecks per statement action, timeouts per transaction.
    let lock_tables: Vec<String> = {
        let mut t: Vec<_> = input
            .processes
            .iter()
            .flat_map(|p| &p.steps)
            .filter(|s| s.transaction.is_some())
            .flat_map(|s| input.statements[s.statement].all())
            .filter(|s| s.lock.is_some() || locks_rows(s))
            .map(|s| s.table.clone())
            .collect();
        t.sort_unstable();
        t.dedup();
        t
    };
    for list in &labels {
        for label in list {
            match label.kind {
                LabelKind::Statement(i) => {
                    let s = &input.statements[i];
                    let mut read_before = false;
                    for part in s.all() {
                        if let Some(lock) = &part.lock
                            && label.tx.is_some()
                        {
                            guards.push(Guard {
                                name: format!("Lock_{}", label.name),
                                kind: "lock",
                                cite: lock.cite.clone(),
                            });
                        }
                        // A recheck after a read in the same atomic step sees the state that
                        // read saw, so switching it off changes nothing: not a guard.
                        let after_read = read_before;
                        read_before |= part.kind == "read";
                        if let Some(recheck) = part.recheck.as_ref().filter(|_| !after_read) {
                            let name = format!("Recheck_{}", label.name);
                            if !guards.iter().any(|g| g.name == name) {
                                guards.push(Guard {
                                    name,
                                    kind: "recheck",
                                    cite: recheck.clone(),
                                });
                            }
                        }
                    }
                }
                LabelKind::Begin => {
                    let ids: BTreeSet<&str> = input
                        .processes
                        .iter()
                        .flat_map(|p| &p.steps)
                        .filter(|s| {
                            s.transaction
                                .as_deref()
                                .and_then(|t| tx_index.get(t))
                                .copied()
                                == label.tx
                        })
                        .flat_map(|s| s.transaction.iter().chain(&s.scope))
                        .map(|id| id.split('@').next().unwrap_or(id))
                        .collect();
                    let timeout = input
                        .transactions
                        .iter()
                        .filter(|t| ids.contains(t.id.as_str()))
                        .flat_map(|t| &t.timeouts)
                        .next();
                    if let Some(timeout) = timeout
                        && !lock_tables.is_empty()
                    {
                        guards.push(Guard {
                            name: format!("Timeout_{}", label.name),
                            kind: "timeout",
                            cite: timeout.clone(),
                        });
                    }
                }
                LabelKind::Commit => {}
            }
        }
    }
    let has_timeout = guards.iter().any(|g| g.kind == "timeout");
    // The tables each step locks: a `FOR UPDATE` read (switched by its guard, maybe SKIP
    // LOCKED), and every UPDATE or DELETE, which locks its rows until commit in Postgres.
    let acquires: BTreeMap<String, Vec<(String, Option<String>, bool)>> = labels
        .iter()
        .flatten()
        .filter_map(|l| match l.kind {
            LabelKind::Statement(i) if l.tx.is_some() => {
                let guard = format!("Lock_{}", l.name);
                let guard = guards.iter().any(|g| g.name == guard).then_some(guard);
                let mut list: Vec<(String, Option<String>, bool)> = Vec::new();
                for x in input.statements[i].all() {
                    let entry = if let Some(lock) = &x.lock {
                        (x.table.clone(), guard.clone(), lock.skip_locked)
                    } else if locks_rows(x) {
                        (x.table.clone(), None, false)
                    } else {
                        continue;
                    };
                    if !list.iter().any(|(t, _, _)| *t == entry.0) {
                        list.push(entry);
                    }
                }
                // A step that starts with a guarded `FOR UPDATE` holds its other locks only
                // because that read serialized it: switching the guard off unlocks the step.
                if let Some((_, Some(g), _)) = list.first().cloned() {
                    for entry in &mut list {
                        entry.1 = Some(g.clone());
                    }
                }
                (!list.is_empty()).then(|| (l.name.clone(), list))
            }
            _ => None,
        })
        .collect();
    let waiting = |label: &str| {
        let blocked: Vec<String> = acquires[label]
            .iter()
            .filter(|(_, _, skip)| !skip)
            .map(|(t, g, _)| match g {
                Some(g) => format!("({g} /\\ ~Free({}, p))", quote(t)),
                None => format!("~Free({}, p)", quote(t)),
            })
            .collect();
        format!(
            "(pc[p] = {} /\\ ({}))",
            quote(label),
            if blocked.is_empty() {
                "FALSE".to_owned()
            } else {
                blocked.join(" \\/ ")
            }
        )
    };

    // Promises from the kinds the facts call for; Terminates is fully generated.
    let mut promises: Vec<Promise> = input
        .kinds
        .iter()
        .filter(|k| input.facts.contains(&k.when.as_str()))
        .map(|k| Promise {
            name: k.name.clone(),
            severity: k.severity,
            text: k.text.clone(),
            hint: Some(k.hint.clone()),
            property: false,
        })
        .collect();
    if has_timeout && input.terminates {
        promises.push(Promise {
            name: super::TERMINATES.to_owned(),
            severity: crate::findings::Severity::Low,
            text: "A transaction waiting for a lock eventually stops waiting, even when the holder never commits.".to_owned(),
            hint: None,
            property: true,
        });
    }

    let all_labels: Vec<&Label> = labels.iter().flatten().collect();
    let _ = writeln!(out, "---- MODULE {} ----", input.module);
    let _ = writeln!(
        out,
        "\\* Generated by `overview-me fv extract` at {}. Edit only between `fill` and `end` lines.",
        input.head
    );
    let _ = writeln!(out, "EXTENDS Integers, FiniteSets, Sequences, TLC");
    if !guards.is_empty() {
        let names: Vec<_> = guards.iter().map(|g| g.name.as_str()).collect();
        let _ = writeln!(out, "CONSTANTS {}", names.join(", "));
        for g in &guards {
            let _ = writeln!(
                out,
                "\\* {}: {} at {}:{}",
                g.name, g.kind, g.cite.path, g.cite.line
            );
        }
    }
    let procs: Vec<String> = input
        .processes
        .iter()
        .enumerate()
        .flat_map(|(p, process)| (1..=process.copies).map(move |c| (p, c)))
        .map(|(p, c)| format!("<<{}, {c}>>", quote(&names[p])))
        .collect();
    let _ = writeln!(out, "Procs == {{{}}}", procs.join(", "));
    let retries: Vec<String> = input
        .processes
        .iter()
        .enumerate()
        .map(|(p, process)| format!("{} :> {}", quote(&names[p]), process.retries))
        .collect();
    let _ = writeln!(
        out,
        "Retries == {}",
        if retries.is_empty() {
            "<<>>".to_owned()
        } else {
            retries.join(" @@ ")
        }
    );
    let tables: Vec<String> = lock_tables.iter().map(|t| quote(t)).collect();
    let _ = writeln!(out, "LockTables == {{{}}}", tables.join(", "));
    if input.timestamps {
        let _ = writeln!(out, "MaxClock == 2");
    }
    let mut gvars = vec!["pc", "holder", "tries"];
    if input.timestamps {
        gvars.extend(["clock", "txStart"]);
    }
    let _ = writeln!(out, "VARIABLES {}", gvars.join(", "));
    out.push('\n');
    hole(
        &mut out,
        "state",
        "declare VARIABLES for the data these statements read and write (use the code's table and column names), \
         and define StateVars == <<…>>, StateInit == …, StateTypeOK == … (finite domains only). \
         Writes inside a transaction become visible to other processes at its commit.",
        "",
    );
    let _ = writeln!(out, "gvars == <<{}>>", gvars.join(", "));
    let _ = writeln!(out, "vars == <<gvars, StateVars>>");
    let _ = writeln!(out, "Free(t, p) == holder[t] \\subseteq {{p}}");
    let _ = writeln!(
        out,
        "Release(p) == holder' = [t \\in LockTables |-> holder[t] \\ {{p}}]"
    );
    let first: Vec<String> = labels
        .iter()
        .enumerate()
        .map(|(p, l)| {
            format!(
                "{} :> {}",
                quote(&names[p]),
                quote(l.first().map_or("done", |l| l.name.as_str()))
            )
        })
        .collect();
    let _ = writeln!(
        out,
        "Start == {}",
        if first.is_empty() {
            "<<>>".to_owned()
        } else {
            first.join(" @@ ")
        }
    );
    let unchanged = |except: &[&str]| -> String {
        let mut keep: Vec<&str> = gvars
            .iter()
            .copied()
            .filter(|v| !except.contains(v))
            .collect();
        keep.retain(|v| *v != "pc");
        if keep.is_empty() {
            String::new()
        } else {
            format!("  /\\ UNCHANGED <<{}>>\n", keep.join(", "))
        }
    };

    let mut next = Vec::new();
    let mut fair = Vec::new();
    for (p, list) in labels.iter().enumerate() {
        let process = &input.processes[p];
        let _ = writeln!(
            out,
            "\n\\* Process {}: {}:{}-{}, {} copies, {} retries",
            names[p],
            process.source.cite.path,
            process.source.cite.line,
            process.source.end,
            process.copies,
            process.retries
        );
        for (i, label) in list.iter().enumerate() {
            let after = list.get(i + 1).map_or("done", |l| l.name.as_str());
            let mut body = format!("  /\\ pc[p] = {}\n", quote(&label.name));
            let mut changed = vec!["pc"];
            match label.kind {
                LabelKind::Begin => {
                    let t = &input.transactions[base_of[label.tx.unwrap_or_default()]];
                    let _ = writeln!(
                        out,
                        "\\* Begin transaction {}:{}",
                        t.source.cite.path, t.source.cite.line
                    );
                    actions.push(Action {
                        name: label.name.clone(),
                        process: names[p].clone(),
                        cite: t.source.cite.clone(),
                        end: t.source.cite.line,
                        parts: Vec::new(),
                        what: "begins a transaction".to_owned(),
                        kind: ActionKind::Begin,
                    });
                    if input.timestamps {
                        body.push_str("  /\\ txStart' = [txStart EXCEPT ![p] = clock]\n");
                        changed.push("txStart");
                    }
                    let _ = write!(out, "{}(p) ==\n{body}", label.name);
                    let _ = writeln!(out, "  /\\ pc' = [pc EXCEPT ![p] = {}]", quote(after));
                    let _ = write!(out, "{}", unchanged(&changed));
                    let _ = writeln!(out, "  /\\ UNCHANGED StateVars");
                }
                LabelKind::Statement(si) => {
                    let s = &input.statements[si];
                    let parts: Vec<String> = s
                        .all()
                        .map(|x| format!("{}:{}", x.source.cite.path, x.source.cite.line))
                        .collect();
                    let tables: Vec<String> = s
                        .all()
                        .map(|x| {
                            format!(
                                "{} {}{}",
                                x.operation,
                                x.table,
                                if x.lock.is_some() { " (locking)" } else { "" }
                            )
                        })
                        .collect();
                    let _ = writeln!(out, "\\* {} — {}", parts.join(", "), tables.join("; "));
                    actions.push(Action {
                        name: label.name.clone(),
                        process: names[p].clone(),
                        cite: s.source.cite.clone(),
                        end: s.source.end,
                        parts: s
                            .all()
                            .skip(1)
                            .map(|x| (x.source.cite.path.clone(), x.source.cite.line, x.source.end))
                            .collect(),
                        what: s
                            .all()
                            .map(|x| {
                                format!(
                                    "{} {}{}",
                                    x.operation,
                                    x.table,
                                    if x.lock.is_some() { " (lock)" } else { "" }
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                        kind: ActionKind::Step,
                    });
                    let recheck = guards.iter().find(|g| {
                        g.kind == "recheck" && g.name == format!("Recheck_{}", label.name)
                    });
                    let mut hint = format!(
                        "the effect of this {} on {} as primed state variables (UNCHANGED for the rest)",
                        s.operation, s.table
                    );
                    if let Some(list) = acquires.get(&label.name) {
                        let mut values = Vec::new();
                        for (t, g, skip) in list {
                            let t = quote(t);
                            match (g, skip) {
                                (Some(g), true) => {
                                    values.push(format!(
                                        "![{t}] = IF {g} /\\ Free({t}, p) THEN {{p}} ELSE @"
                                    ));
                                    let _ = write!(
                                        hint,
                                        "; SKIP LOCKED: when ~Free({t}, p) the locked rows are not returned"
                                    );
                                }
                                (Some(g), false) => {
                                    let _ = writeln!(body, "  /\\ {g} => Free({t}, p)");
                                    values.push(format!("![{t}] = IF {g} THEN {{p}} ELSE @"));
                                }
                                (None, _) => {
                                    let _ = writeln!(body, "  /\\ Free({t}, p)");
                                    values.push(format!("![{t}] = {{p}}"));
                                }
                            }
                        }
                        let _ = writeln!(
                            body,
                            "  /\\ holder' = [holder EXCEPT {}]",
                            values.join(", ")
                        );
                        changed.push("holder");
                        fair.push(label.name.clone());
                    }
                    if let Some(g) = recheck {
                        let _ = write!(
                            hint,
                            "; the update's status condition holds only when {} is TRUE",
                            g.name
                        );
                    }
                    let _ = writeln!(out, "{}_effect(p) ==", label.name);
                    hole(&mut out, &label.name, &hint, "  ");
                    let _ = write!(out, "{}(p) ==\n{body}", label.name);
                    let _ = writeln!(out, "  /\\ {}_effect(p)", label.name);
                    let _ = writeln!(out, "  /\\ pc' = [pc EXCEPT ![p] = {}]", quote(after));
                    let _ = write!(out, "{}", unchanged(&changed));
                }
                LabelKind::Commit => {
                    let t = &input.transactions[base_of[label.tx.unwrap_or_default()]];
                    let _ = writeln!(
                        out,
                        "\\* Commit transaction {}:{}",
                        t.source.cite.path, t.source.cite.line
                    );
                    actions.push(Action {
                        name: label.name.clone(),
                        process: names[p].clone(),
                        cite: t.source.cite.clone(),
                        end: t.source.cite.line,
                        parts: Vec::new(),
                        what: "commits".to_owned(),
                        kind: ActionKind::Commit,
                    });
                    let _ = writeln!(out, "{}_effect(p) ==", label.name);
                    hole(
                        &mut out,
                        &label.name,
                        "make the transaction's writes visible (or TRUE /\\ UNCHANGED StateVars if they already are)",
                        "  ",
                    );
                    let _ = write!(out, "{}(p) ==\n{body}", label.name);
                    let _ = writeln!(out, "  /\\ {}_effect(p)\n  /\\ Release(p)", label.name);
                    let _ = writeln!(out, "  /\\ pc' = [pc EXCEPT ![p] = {}]", quote(after));
                    let _ = write!(out, "{}", unchanged(&["pc", "holder"]));
                }
            }
            next.push(format!("{}(p)", label.name));
        }
        // A failure anywhere: the open transaction rolls back and the job retries from the start.
        let undo = format!("{}_undo", names[p]);
        let _ = writeln!(
            out,
            "\\* Failure of {} (crash, error or abort): its open transaction rolls back",
            names[p]
        );
        let _ = writeln!(out, "{undo}(p) ==");
        hole(
            &mut out,
            &undo,
            "discard the writes of p's open transaction (TRUE /\\ UNCHANGED StateVars if none are staged)",
            "  ",
        );
        let _ = writeln!(out, "{}_fail(p) ==", names[p]);
        let names_of: Vec<String> = list.iter().map(|l| quote(&l.name)).collect();
        let _ = writeln!(out, "  /\\ pc[p] \\in {{{}}}", names_of.join(", "));
        let _ = writeln!(out, "  /\\ {undo}(p) /\\ Release(p)");
        let _ = writeln!(
            out,
            "  /\\ IF tries[p] < Retries[p[1]] THEN pc' = [pc EXCEPT ![p] = Start[p[1]]] /\\ tries' = [tries EXCEPT ![p] = @ + 1]"
        );
        let _ = writeln!(
            out,
            "                             ELSE pc' = [pc EXCEPT ![p] = \"done\"] /\\ tries' = tries"
        );
        let _ = write!(out, "{}", unchanged(&["pc", "holder", "tries"]));
        next.push(format!("{}_fail(p)", names[p]));
        for g in guards.iter().filter(|g| g.kind == "timeout") {
            let Some(begin) = list
                .iter()
                .position(|l| g.name == format!("Timeout_{}", l.name))
            else {
                continue;
            };
            let tx = list[begin].tx;
            // The transaction's own timeout covers all its waits; a scoped helper's covers only
            // the steps inside that helper.
            let own = !input.transactions[base_of[tx.unwrap_or_default()]]
                .timeouts
                .is_empty();
            let cases: Vec<String> = list
                .iter()
                .filter(|l| {
                    l.tx == tx && acquires.contains_key(&l.name) && (own || l.scoped_timeout)
                })
                .map(|l| waiting(&l.name))
                .collect();
            if cases.is_empty() {
                continue;
            }
            let name = format!("{}_timeout", list[begin].name);
            let _ = writeln!(
                out,
                "\\* Lock timeout {}:{}: a waiting statement gives up and the transaction aborts",
                g.cite.path, g.cite.line
            );
            let _ = writeln!(out, "{name}(p) ==\n  /\\ {}", g.name);
            let _ = writeln!(out, "  /\\ {}", cases.join(" \\/ "));
            let _ = writeln!(out, "  /\\ {undo}(p) /\\ Release(p)");
            let _ = writeln!(
                out,
                "  /\\ IF tries[p] < Retries[p[1]] THEN pc' = [pc EXCEPT ![p] = Start[p[1]]] /\\ tries' = [tries EXCEPT ![p] = @ + 1]"
            );
            let _ = writeln!(
                out,
                "                             ELSE pc' = [pc EXCEPT ![p] = \"done\"] /\\ tries' = tries"
            );
            let _ = write!(out, "{}", unchanged(&["pc", "holder", "tries"]));
            next.push(format!("{name}(p)"));
            fair.push(name);
        }
    }
    if input.timestamps {
        let _ = writeln!(
            out,
            "\nTick == clock < MaxClock /\\ clock' = clock + 1 /\\ UNCHANGED <<pc, holder, tries, txStart, StateVars>>"
        );
    }

    let label_set: Vec<String> = all_labels
        .iter()
        .map(|l| quote(&l.name))
        .chain(std::iter::once(quote("done")))
        .collect();
    let _ = writeln!(out, "\nInit ==");
    let _ = writeln!(out, "  /\\ pc = [p \\in Procs |-> Start[p[1]]]");
    let _ = writeln!(out, "  /\\ holder = [t \\in LockTables |-> {{}}]");
    let _ = writeln!(out, "  /\\ tries = [p \\in Procs |-> 0]");
    if input.timestamps {
        let _ = writeln!(out, "  /\\ clock = 0\n  /\\ txStart = [p \\in Procs |-> 0]");
    }
    let _ = writeln!(out, "  /\\ StateInit");
    let steps = if next.is_empty() {
        "FALSE".to_owned()
    } else {
        next.join(" \\/ ")
    };
    let _ = writeln!(
        out,
        "Next == (\\E p \\in Procs: {steps}){}",
        if input.timestamps { " \\/ Tick" } else { "" }
    );
    let fairness: String = if has_timeout && input.terminates {
        fair.iter()
            .map(|f| format!(" /\\ \\A p \\in Procs: WF_vars({f}(p))"))
            .collect()
    } else {
        String::new()
    };
    let _ = writeln!(out, "Spec == Init /\\ [][Next]_vars{fairness}");
    let _ = writeln!(out, "TypeOK ==");
    let _ = writeln!(out, "  /\\ pc \\in [Procs -> {{{}}}]", label_set.join(", "));
    let _ = writeln!(out, "  /\\ holder \\in [LockTables -> SUBSET Procs]");
    let _ = writeln!(out, "  /\\ tries \\in [Procs -> 0..1]");
    if input.timestamps {
        let _ = writeln!(
            out,
            "  /\\ clock \\in 0..MaxClock\n  /\\ txStart \\in [Procs -> 0..MaxClock]"
        );
    }
    let _ = writeln!(out, "  /\\ StateTypeOK");

    for promise in &promises {
        let _ = writeln!(
            out,
            "\n\\* Promise {} ({}): {}",
            promise.name,
            promise.severity.label().to_lowercase(),
            promise.text
        );
        if let Some(hint) = &promise.hint {
            let _ = writeln!(out, "{} ==", promise.name);
            hole(&mut out, &promise.name, hint, "  ");
        } else {
            let waits: Vec<String> = acquires.keys().map(|l| waiting(l)).collect();
            let _ = writeln!(
                out,
                "Waiting(p) == {}",
                if waits.is_empty() {
                    "FALSE".to_owned()
                } else {
                    waits.join(" \\/ ")
                }
            );
            let _ = writeln!(
                out,
                "{} == \\A p \\in Procs: [](Waiting(p) => <>~Waiting(p))",
                promise.name
            );
        }
    }
    out.push('\n');
    hole(
        &mut out,
        "added",
        "optional extra promises: before each, a line `\\* promise Name (critical|low): one sentence`",
        "",
    );
    let _ = writeln!(out, "====");
    Skeleton {
        text: out,
        actions,
        guards,
        promises,
    }
}

/// The text with every fill region emptied: what the generator owns.
pub(super) fn skeleton_of(text: &str) -> String {
    regions(text).0
}

/// The skeleton and the filled regions by id.
pub(super) fn regions(text: &str) -> (String, BTreeMap<String, String>) {
    let mut skeleton = String::new();
    let mut fills = BTreeMap::new();
    let mut open: Option<(String, String)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some((id, body)) = open.as_mut() {
            if trimmed.strip_prefix(END) == Some(id.as_str()) {
                fills.insert(id.clone(), std::mem::take(body));
                open = None;
                skeleton.push_str(line);
                skeleton.push('\n');
            } else {
                body.push_str(line);
                body.push('\n');
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(FILL)
            && let Some((id, _)) = rest.split_once(':')
        {
            open = Some((id.to_owned(), String::new()));
        }
        skeleton.push_str(line);
        skeleton.push('\n');
    }
    if let Some((id, body)) = open {
        fills.insert(id, body);
    }
    (skeleton, fills)
}

/// Puts fills into a skeleton; regions with no fill stay empty.
pub(super) fn fill(skeleton: &str, fills: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for line in skeleton.lines() {
        out.push_str(line);
        out.push('\n');
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix(FILL)
            && let Some((id, _)) = rest.split_once(':')
            && let Some(body) = fills.get(id)
        {
            out.push_str(body);
        }
    }
    out
}

/// A region counts as filled when it has a line that is not a comment.
pub(super) fn filled(body: &str) -> bool {
    body.lines().any(|l| {
        let l = l.trim();
        !l.is_empty() && !l.starts_with("\\*")
    })
}

/// `\* promise Name (critical|low): text` lines in the added region.
pub(super) fn added_promises(fills: &BTreeMap<String, String>) -> Vec<Promise> {
    fills
        .get("added")
        .map(|body| {
            body.lines()
                .filter_map(|l| {
                    let rest = l.trim().strip_prefix("\\* promise ")?;
                    let (head, text) = rest.split_once(':')?;
                    let (name, severity) = head.trim().split_once(' ')?;
                    let severity = match severity.trim().trim_matches(['(', ')']) {
                        "critical" => crate::findings::Severity::Critical,
                        "low" => crate::findings::Severity::Low,
                        _ => return None,
                    };
                    Some(Promise {
                        name: name.to_owned(),
                        severity,
                        text: text.trim().to_owned(),
                        hint: None,
                        property: false,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// An UPDATE or DELETE: Postgres locks the rows it changes until the transaction ends.
fn locks_rows(s: &Statement) -> bool {
    matches!(s.operation.as_str(), "update" | "delete")
}
