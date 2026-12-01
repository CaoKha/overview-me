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
    /// The model's starting values of the variables the trace changes.
    pub start: BTreeMap<String, String>,
    pub steps: Vec<Step>,
    /// The step after which the promise is broken.
    #[serde(rename = "breaksAt")]
    pub breaks_at: usize,
    /// For a liveness violation, the step the run loops back to; -1 means it stops for good.
    #[serde(rename = "loopsTo", skip_serializing_if = "Option::is_none")]
    pub loops_to: Option<i64>,
}

#[derive(Debug, Serialize)]
pub(super) struct Process {
    pub name: String,
    /// The function the process starts in, as `path:line`.
    pub root: String,
    pub copy: u32,
}

#[derive(Debug, Serialize)]
pub(super) struct Step {
    pub n: usize,
    /// The process that takes the step; none for a clock tick.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    /// begin, statement, commit, fail (the transaction errors and rolls back), timeout (a lock
    /// wait gives up) or tick (the clock advances).
    pub kind: &'static str,
    /// The code the step runs, as `path:line` or `path:start-end`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub code: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub what: String,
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
fn named(v: &Value, keys: &[(String, String)], names: &[String]) -> String {
    let mut out = text(v);
    for ((key, _), name) in keys.iter().zip(names) {
        out = out.replace(key, &format!("\"{name}\""));
    }
    out
}

/// The process keys of a `pc` value, `(<<"job", 1>> :> "x" @@ ...)`, in order, with their pcs.
fn pcs(state: &Value) -> Vec<(String, String)> {
    let pc = state.get("pc").map(text).unwrap_or_default();
    super::report::entries(&pc)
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

pub(super) fn build(
    group: &Group,
    promise: &str,
    trace_id: &str,
    trace: &[TraceStep],
    loops_to: Option<i64>,
) -> Option<Schedule> {
    let first = trace.first()?;
    let keys = pcs(&first.state);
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
    let bookkeeping = ["pc", "holder", "tries", "txStart", "clock"];
    let mut changed = std::collections::BTreeSet::new();
    let mut steps: Vec<Step> = Vec::new();
    for pair in trace.windows(2) {
        let (before, after) = (&pair[0].state, &pair[1].state);
        let action = pair[1].action.as_deref().unwrap_or("step");
        let action = action.split(['(', ' ', '[']).next().unwrap_or(action);
        let (pb, pa) = (pcs(before), pcs(after));
        let moved = pb.iter().zip(&pa).position(|(x, y)| x.1 != y.1);
        let known = group.actions.iter().find(|a| a.name == action);
        let (kind, process) = if action == "Tick" {
            ("tick", None)
        } else if action.ends_with("_fail") {
            ("fail", moved)
        } else if action.ends_with("_timeout") {
            ("timeout", moved)
        } else {
            match known.map(|a| a.kind) {
                Some(ActionKind::Begin) => ("begin", moved),
                Some(ActionKind::Commit) => ("commit", moved),
                _ => ("statement", moved),
            }
        };
        let code = known
            .filter(|_| kind == "statement" || kind == "begin" || kind == "commit")
            .map(|a| {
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
            })
            .unwrap_or_default();
        let mut changes = BTreeMap::new();
        if let (Some(b), Some(a)) = (before.as_object(), after.as_object()) {
            for (k, new) in a.iter().filter(|(k, _)| !bookkeeping.contains(&k.as_str())) {
                if b.get(k) != Some(new) {
                    changed.insert(k.clone());
                    changes.insert(k.clone(), named(new, &keys, &names));
                }
            }
        }
        let process = process.and_then(|i| names.get(i).cloned());
        let n = steps.len() + 1;
        // A replay pauses here: the step before belongs to another process.
        // A clock tick never waits, and the step after it waits on the last process step.
        let wait_for = process.as_ref().and(
            steps
                .iter()
                .rev()
                .find(|prev| prev.process.is_some())
                .filter(|prev| prev.process != process)
                .map(|prev| prev.n),
        );
        steps.push(Step {
            n,
            process,
            kind,
            code,
            what: known.map(|a| a.what.clone()).unwrap_or_default(),
            wait_for,
            changes,
        });
    }
    let start = first
        .state
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, _)| changed.contains(*k))
                .map(|(k, v)| (k.clone(), named(v, &keys, &names)))
                .collect()
        })
        .unwrap_or_default();
    Some(Schedule {
        group: group.id.clone(),
        promise: promise.to_owned(),
        trace: trace_id.to_owned(),
        processes,
        start,
        breaks_at: steps.len(),
        steps,
        loops_to,
    })
}
