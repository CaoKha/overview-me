//! A violation's trace as a replay schedule: every step in order, with the process that takes it,
//! the code it stands for, and the step it must wait for. A test drives the real code from it.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use super::Group;
use super::results::TraceStep;
use super::skeleton::ActionKind;

#[derive(Debug, Serialize)]
pub(super) struct Schedule {
    pub group: String,
    pub promise: String,
    /// The trace id a replay records in the map.
    pub trace: String,
    /// Each process copy the trace runs, by the name the steps use.
    pub processes: Vec<Process>,
    /// Every model value at the start: the fixture the replay sets up, read-only inputs included.
    pub start: BTreeMap<String, String>,
    pub steps: Vec<Step>,
    /// The step after which the promise is broken.
    #[serde(rename = "breaksAt")]
    pub breaks_at: usize,
    /// For a liveness violation, the step the run loops back to; -1 means it stops for good.
    #[serde(rename = "loopsTo", skip_serializing_if = "Option::is_none")]
    pub loops_to: Option<i64>,
    /// For a liveness violation: each unfinished process and the statement it waits at.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<Pending>,
    /// For a liveness violation: the tables each process still holds a lock on at the end.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub holders: BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
pub(super) struct Process {
    pub name: String,
    /// The function the process starts in, as `path:line`.
    pub root: String,
    pub copy: u32,
}

#[derive(Debug, Serialize)]
pub(super) struct Pending {
    pub process: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub code: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub what: String,
}

#[derive(Debug, Serialize)]
pub(super) struct Step {
    pub n: usize,
    /// The process that takes the step; none for a clock tick.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    /// begin, statement, commit, fail (the transaction errors and rolls back), timeout (a lock
    /// wait gives up and the transaction aborts) or tick (the clock advances).
    pub kind: &'static str,
    /// The code the step runs, as `path:line` or `path:start-end`. For a fail or a timeout, the
    /// statement where it strikes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub code: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub what: String,
    /// After a fail or a timeout: "retries from the start" or "stops".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<&'static str>,
    /// The step that must finish before this one starts, when another process took it: the
    /// replay's pause point.
    #[serde(rename = "waitFor", skip_serializing_if = "Option::is_none")]
    pub wait_for: Option<usize>,
    /// Model values the step changed.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub changes: BTreeMap<String, String>,
}

fn text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// A model value with each process key, `<<"job", 2>>`, written as its process name.
fn named(v: &str, keys: &[(String, String)], names: &[String]) -> String {
    let mut out = v.to_owned();
    for ((key, _), name) in keys.iter().zip(names) {
        out = out.replace(key, &format!("\"{name}\""));
    }
    out
}

/// The per-process entries of a variable such as `pc` or `tries`, `(<<"job", 1>> :> v @@ ...)`.
fn per_process(state: &Value, var: &str) -> Vec<(String, String)> {
    let v = state.get(var).map(text).unwrap_or_default();
    super::report::entries(&v)
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// `<<"job", 2>>` as `("job", 2)`.
fn parse_key(key: &str) -> Option<(String, u32)> {
    let inner = key.strip_prefix("<<")?.strip_suffix(">>")?;
    let (name, n) = inner.rsplit_once(", ")?;
    Some((name.trim_matches('"').to_owned(), n.trim().parse().ok()?))
}

/// An action's code as `path:line` or `path:start-end`, merged statements included.
fn code_of(a: &super::skeleton::Action) -> Vec<String> {
    let range = |path: &str, from: usize, to: usize| {
        if to > from {
            format!("{path}:{from}-{to}")
        } else {
            format!("{path}:{from}")
        }
    };
    std::iter::once(range(&a.cite.path, a.cite.line, a.end))
        .chain(a.parts.iter().map(|(p, f, t)| range(p, *f, *t)))
        .collect()
}

pub(super) fn build(
    group: &Group,
    promise: &str,
    trace_id: &str,
    trace: &[TraceStep],
    loops_to: Option<i64>,
) -> Option<Schedule> {
    let first = trace.first()?;
    let keys = per_process(&first.state, "pc");
    let names: Vec<String> = keys
        .iter()
        .map(|(k, _)| {
            parse_key(k).map_or_else(
                || k.clone(),
                |(name, n)| {
                    if keys
                        .iter()
                        .filter(|(o, _)| o.contains(&format!("\"{name}\"")))
                        .count()
                        > 1
                    {
                        format!("{name} #{n}")
                    } else {
                        name
                    }
                },
            )
        })
        .collect();
    let processes = keys
        .iter()
        .zip(&names)
        .filter_map(|((k, _), name)| {
            let (root, copy) = parse_key(k)?;
            let p = group.processes.iter().find(|p| super::root_of(p) == root)?;
            Some(Process {
                name: name.clone(),
                root: format!("{}:{}", p.source.cite.path, p.source.cite.line),
                copy,
            })
        })
        .collect();
    let action_named = |label: &str| {
        let label = label.trim_matches('"');
        group.actions.iter().find(|a| a.name == label)
    };
    let fails: Vec<String> = group
        .processes
        .iter()
        .map(|p| format!("{}_fail", super::root_of(p)))
        .collect();
    let bookkeeping = ["pc", "holder", "tries", "txStart"];
    let mut steps: Vec<Step> = Vec::new();
    for pair in trace.windows(2) {
        let (before, after) = (&pair[0].state, &pair[1].state);
        let action = pair[1].action.as_deref().unwrap_or("step");
        let action = action.split(['(', ' ', '[']).next().unwrap_or(action);
        // The process that moved: its pc changed, or a retry bumped its tries at the same pc.
        let (pb, pa) = (per_process(before, "pc"), per_process(after, "pc"));
        let (tb, ta) = (per_process(before, "tries"), per_process(after, "tries"));
        let moved = (0..keys.len()).find(|&i| {
            pb.get(i).map(|x| &x.1) != pa.get(i).map(|x| &x.1)
                || tb.get(i).map(|x| &x.1) != ta.get(i).map(|x| &x.1)
        });
        // A known action first: a statement may well be named `..._timeout`.
        let known = group.actions.iter().find(|a| a.name == action);
        let kind = match known.map(|a| a.kind) {
            Some(ActionKind::Begin) => "begin",
            Some(ActionKind::Commit) => "commit",
            Some(_) => "statement",
            None if action == "Tick" => "tick",
            None if fails.iter().any(|f| f == action) => "fail",
            None if action.ends_with("_timeout") => "timeout",
            None => "step",
        };
        let process = if kind == "tick" { None } else { moved };
        let (code, what, outcome) = match (kind, known, process) {
            (_, Some(a), _) => (code_of(a), a.what.clone(), None),
            ("fail" | "timeout", None, Some(i)) => {
                // Where it strikes: the statement the process was at.
                let at = pb.get(i).and_then(|(_, label)| action_named(label));
                let stops = pa
                    .get(i)
                    .is_some_and(|(_, label)| label.trim_matches('"') == "done");
                (
                    at.map(code_of).unwrap_or_default(),
                    at.map(|a| a.what.clone()).unwrap_or_default(),
                    Some(if stops {
                        "stops"
                    } else {
                        "retries from the start"
                    }),
                )
            }
            _ => (Vec::new(), String::new(), None),
        };
        let mut changes = BTreeMap::new();
        if let (Some(b), Some(a)) = (before.as_object(), after.as_object()) {
            for (k, new) in a.iter().filter(|(k, _)| !bookkeeping.contains(&k.as_str())) {
                if b.get(k) != Some(new) {
                    changes.insert(k.clone(), named(&text(new), &keys, &names));
                }
            }
        }
        let process = process.and_then(|i| names.get(i).cloned());
        // A replay pauses here: the last step a process took was another process's. A clock
        // tick never waits.
        let wait_for = process.as_ref().and(
            steps
                .iter()
                .rev()
                .find(|prev| prev.process.is_some())
                .filter(|prev| prev.process != process)
                .map(|prev| prev.n),
        );
        steps.push(Step {
            n: steps.len() + 1,
            process,
            kind,
            code,
            what,
            outcome,
            wait_for,
            changes,
        });
    }
    let start = first
        .state
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, _)| !bookkeeping.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), named(&text(v), &keys, &names)))
                .collect()
        })
        .unwrap_or_default();
    // A liveness run ends with processes stuck: where each waits, and who holds the locks.
    let (mut pending, mut holders) = (Vec::new(), BTreeMap::new());
    if loops_to.is_some()
        && let Some(last) = trace.last()
    {
        for ((_, label), name) in per_process(&last.state, "pc").iter().zip(&names) {
            if label.trim_matches('"') == "done" {
                continue;
            }
            let at = action_named(label);
            pending.push(Pending {
                process: name.clone(),
                code: at.map(code_of).unwrap_or_default(),
                what: at.map(|a| a.what.clone()).unwrap_or_default(),
            });
        }
        let holder = last.state.get("holder").map(text).unwrap_or_default();
        let inner = holder.trim().trim_start_matches('[').trim_end_matches(']');
        for field in super::report::split_top(inner, ", ") {
            if let Some((table, set)) = field.split_once(" |-> ")
                && set.trim() != "{}"
            {
                holders.insert(table.trim().to_owned(), named(set.trim(), &keys, &names));
            }
        }
    }
    Some(Schedule {
        group: group.id.clone(),
        promise: promise.to_owned(),
        trace: trace_id.to_owned(),
        processes,
        start,
        breaks_at: steps.len(),
        steps,
        loops_to,
        pending,
        holders,
    })
}
