//! Render the deterministic results and the slots for prose into a standalone overview.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::results::{self, TraceStep, Verdict};
use super::skeleton::{self, ActionKind, Promise};
use super::{Cite, Config, ConfigKind, FvMap, Group, shell_quote};
use crate::git::Git;
use crate::render::{SLOT, plural, slot};

fn cell(value: &str) -> String {
    value.replace('|', "\\|").replace(['\r', '\n'], " ")
}

fn citations<'a>(cites: impl IntoIterator<Item = &'a Cite>) -> String {
    cites
        .into_iter()
        .map(|c| {
            let mut text = format!("`{}:{}`", cell(&c.path), c.line);
            if !c.symbol.is_empty() {
                let _ = write!(text, " (`{}`)", cell(&c.symbol));
            }
            text
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Splits `s` at `sep` outside quotes and brackets (`()`, `[]`, `{}`, `<<>>`).
pub(super) fn split_top<'a>(s: &'a str, sep: &str) -> Vec<&'a str> {
    let (mut depth, mut quoted, mut start, mut out) = (0i32, false, 0, Vec::new());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Only whole characters: a key such as `comptesÉpargne` has multi-byte ones.
        if !s.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let rest = &s[i..];
        match bytes[i] {
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ if rest.starts_with("<<") => {
                depth += 1;
                i += 1;
            }
            _ if rest.starts_with(">>") => {
                depth -= 1;
                i += 1;
            }
            _ if depth == 0 && rest.starts_with(sep) => {
                out.push(&s[start..i]);
                start = i + sep.len();
                i = start;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

/// The entries of a TLA+ function value `(k1 :> v1 @@ k2 :> v2)`, if `text` is one.
pub(super) fn entries(text: &str) -> Option<Vec<(&str, &str)>> {
    let inner = text.strip_prefix('(')?.strip_suffix(')')?;
    split_top(inner, " @@ ")
        .into_iter()
        .map(|e| match split_top(e, " :> ").as_slice() {
            [k, v] => Some((*k, *v)),
            _ => None,
        })
        .collect()
}

/// `<<"name", 2>>` as `name #2`, or `name` when the process has one copy.
fn who(key: &str, keys: &[&str]) -> String {
    let inner = key.trim_start_matches("<<").trim_end_matches(">>");
    let Some((name, n)) = inner.rsplit_once(", ") else {
        return key.to_owned();
    };
    let name = name.trim_matches('"');
    let copies = keys
        .iter()
        .filter(|k| k.contains(&format!("\"{name}\"")))
        .count();
    if copies > 1 {
        format!("{name} #{n}")
    } else {
        name.to_owned()
    }
}

fn text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// Variables the skeleton keeps for itself; the step's words already say what they show.
const BOOKKEEPING: &[&str] = &["pc", "holder", "tries", "txStart"];

/// A step's SQL in a few words: `lock tradesInPerp · update referees`.
fn gist(what: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in what.split(", ") {
        let words: Vec<&str> = part.split_whitespace().collect();
        let (op, table) = match words.as_slice() {
            [op, table, "(lock)"] if *op == "select" => ("lock", *table),
            [op, table, ..] => (if *op == "select" { "read" } else { *op }, *table),
            _ => continue,
        };
        let item = format!("{op} {table}");
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out.join(" · ")
}

/// A TLA+ value for reading: strings without their quotes, processes by name.
fn plain(v: &str, keys: &[&str]) -> String {
    let v = v.trim();
    let mut v = v
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(v)
        .to_owned();
    for key in keys {
        v = v.replace(key, &who(key, keys));
    }
    v
}

/// A counterexample as numbered steps: consecutive steps of one process read as one line, with
/// the process and the model values it changed. The last line is where the promise breaks.
fn trace_lanes(md: &mut String, group: &Group, trace: &[TraceStep]) {
    let Some(first) = trace.first().and_then(|s| s.state.as_object()) else {
        return;
    };
    let pc = first.get("pc").map(text).unwrap_or_default();
    let keys: Vec<&str> = entries(&pc)
        .map(|e| e.into_iter().map(|(k, _)| k).collect())
        .unwrap_or_default();
    let shown = |k: &str| !BOOKKEEPING.contains(&k) && k != "clock";
    // Each step: its lane, its words, and the model values it changed.
    struct Row {
        lane: usize,
        title: String,
        changes: Vec<String>,
    }
    let ticks = trace.iter().any(|s| s.action.as_deref() == Some("Tick"));
    let mut head: Vec<String> = keys.iter().map(|k| who(k, &keys)).collect();
    if ticks {
        head.push("time".to_owned());
    }
    let mut changed_vars = std::collections::BTreeSet::new();
    let mut rows: Vec<Row> = Vec::new();
    for pair in trace.windows(2) {
        let (before, after) = (&pair[0].state, &pair[1].state);
        let action = pair[1].action.as_deref().unwrap_or("step");
        let action = action.split(['(', ' ', '[']).next().unwrap_or(action);
        let (pc_before, pc_after) = (
            before.get("pc").map(text).unwrap_or_default(),
            after.get("pc").map(text).unwrap_or_default(),
        );
        let moved = entries(&pc_before)
            .zip(entries(&pc_after))
            .and_then(|(b, a)| b.iter().zip(&a).position(|(x, y)| x.1 != y.1));
        let known = group.actions.iter().find(|a| a.name == action);
        let lane = moved.unwrap_or_default();
        let (lane, title) = if action == "Tick" {
            (head.len() - 1, "tick".to_owned())
        } else if action.ends_with("_fail") {
            (lane, "fails".to_owned())
        } else if action.ends_with("_timeout") {
            (lane, "lock timeout".to_owned())
        } else {
            match known {
                Some(a) if a.kind == ActionKind::Begin => (lane, "begin".to_owned()),
                Some(a) if a.kind == ActionKind::Commit => (lane, "commit".to_owned()),
                Some(a) => {
                    let name = super::short_symbol(&a.cite.symbol);
                    (
                        lane,
                        if name.is_empty() {
                            gist(&a.what)
                        } else {
                            name.to_owned()
                        },
                    )
                }
                None => (lane, action.to_owned()),
            }
        };
        let mut changes = Vec::new();
        if let (Some(b), Some(a)) = (before.as_object(), after.as_object()) {
            for (k, new) in a.iter().filter(|(k, _)| shown(k)) {
                let (old, new) = (b.get(k).map(text).unwrap_or_default(), text(new));
                if old == new {
                    continue;
                }
                changed_vars.insert(k.clone());
                match (entries(&old), entries(&new)) {
                    (Some(o), Some(n)) if o.len() == n.len() => {
                        for ((key, _), (_, nv)) in o.iter().zip(&n).filter(|(x, y)| x.1 != y.1) {
                            changes.push(format!(
                                "`{k}[{}]` = {}",
                                who(key, &keys),
                                cell(&plain(nv, &keys))
                            ));
                        }
                    }
                    _ => changes.push(format!("`{k}` = {}", cell(&plain(&new, &keys)))),
                }
            }
        }
        // Consecutive steps of one process read as one line.
        if let Some(prev) = rows.last_mut()
            && prev.lane == lane
        {
            // Several statements of one function read as that function once.
            if prev.title.rsplit(" · ").next() != Some(title.as_str()) {
                prev.title = format!("{} · {}", prev.title, title);
            }
            prev.changes.extend(changes);
            continue;
        }
        rows.push(Row {
            lane,
            title,
            changes,
        });
    }
    // The start, for the variables the trace changes.
    let start: Vec<String> = first
        .iter()
        .filter(|(k, _)| changed_vars.contains(*k))
        .map(|(k, v)| {
            let v = text(v);
            match entries(&v) {
                Some(e) if !e.is_empty() && e.windows(2).all(|w| w[0].1 == w[1].1) => {
                    format!("`{k}` = {} for each", cell(&plain(e[0].1, &keys)))
                }
                _ => format!("`{k}` = {}", cell(&plain(&v, &keys))),
            }
        })
        .collect();
    if !start.is_empty() {
        let _ = writeln!(md, "At the start: {}.\n", start.join(", "));
    }
    let last = rows.len().saturating_sub(1);
    for (i, row) in rows.iter().enumerate() {
        let changes = if row.changes.is_empty() {
            String::new()
        } else {
            format!(": {}", row.changes.join(", "))
        };
        let _ = writeln!(
            md,
            "{}. `{}` ({}){changes}{}",
            i + 1,
            row.title,
            cell(&head[row.lane]),
            if i == last {
                ". **The promise breaks here.**"
            } else {
                ""
            }
        );
    }
}

/// A model as a flow diagram: one lane per process with its steps in code order, and a lane of
/// the tables the steps lock or write.
fn flow_block(group: &Group) -> String {
    use serde_json::{Map, json};
    let mut nodes = Map::new();
    let mut tiers = Vec::new();
    let mut edges: Vec<Value> = Vec::new();
    let mut tables: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    // `then` arrows carry a label; table arrows say lock (solid) or write (dashed) by style.
    let edge = |edges: &mut Vec<Value>, from: &str, to: &str, text: &str| {
        if !edges.iter().any(|e| e[0] == from && e[1] == to) {
            edges.push(match text {
                "then" => json!([from, to, "then"]),
                "locks" => json!([from, to]),
                _ => json!([from, to, "", "dashed"]),
            });
        }
    };
    for (pi, p) in group.processes.iter().enumerate() {
        let mut ids: Vec<String> = Vec::new();
        for (k, step) in p.steps.iter().enumerate() {
            let st = &group.statements[step.statement];
            let key = format!("p{pi}s{k}");
            let name = super::short_symbol(&st.source.cite.symbol);
            let what: Vec<String> = st
                .all()
                .map(|x| {
                    format!(
                        "{} {}{}",
                        x.operation,
                        x.table,
                        if x.lock.is_some() { " (lock)" } else { "" }
                    )
                })
                .collect();
            nodes.insert(
                key.clone(),
                json!({
                    "label": crate::flow::label(if name.is_empty() { &st.table } else { name }),
                    "note": gist(&what.join(", ")),
                    "paths": [format!("{}:{}", st.source.cite.path, st.source.cite.line)],
                }),
            );
            if let Some(prev) = ids.last() {
                edge(&mut edges, prev.as_str(), &key, "then");
            }
            for x in st.all() {
                let verb = if x.lock.is_some() {
                    "locks"
                } else if x.kind == "write" {
                    x.operation.as_str()
                } else {
                    continue;
                };
                let table = format!("t_{}", x.table);
                tables
                    .entry(table.clone())
                    .or_insert_with(|| format!("{}:{}", x.source.cite.path, x.source.cite.line));
                edge(&mut edges, &key, &table, verb);
            }
            ids.push(key);
        }
        let root = super::short_symbol(&p.source.cite.symbol);
        let name = if p.copies > 1 {
            format!("{root} ×{}", p.copies)
        } else {
            root.to_owned()
        };
        tiers.push(json!([{ "name": name, "ids": ids }]));
    }
    for (key, path) in &tables {
        nodes.insert(
            key.clone(),
            json!({ "label": crate::flow::label(key.trim_start_matches("t_")), "kind": "existing store", "paths": [path] }),
        );
    }
    // The tables sit between the first process and the others, so arrows run straight to them.
    if !tables.is_empty() {
        let at = tiers.len().min(1);
        tiers.insert(
            at,
            json!([{ "name": "tables", "ids": tables.keys().collect::<Vec<_>>() }]),
        );
    }
    let block = json!({ "nodes": nodes, "tiers": tiers, "edges": edges });
    format!(
        "```flow\n{}\n```\n",
        serde_json::to_string_pretty(&block).unwrap_or_default()
    )
}

pub(super) fn render(
    git: &Git,
    root: &Path,
    groups: &[Group],
    configs: &[Config],
    map: &FvMap,
    fresh: bool,
    only: &[String],
) -> Result<()> {
    let (version, results, _) = results::load(git, root, configs)?;
    let mut findings: Vec<(&Group, Promise, &results::Verdict)> = Vec::new();
    let mut errors = Vec::new();
    for group in groups {
        let text = fs::read_to_string(root.join(group.spec()))?;
        let added = skeleton::added_promises(&skeleton::regions(&text).1);
        for p in group.promises.iter().chain(&added) {
            let violated = configs.iter().find(|c| {
                c.group == group.id
                    && matches!(&c.kind, ConfigKind::Main { promise } if *promise == p.name)
            });
            if let Some(c) = violated
                && results[&c.key()].valid_for(c)
                && results[&c.key()].exit != 0
            {
                findings.push((group, p.clone(), &results[&c.key()]));
            }
        }
    }
    // Each violation's trace id: a replay counts only for the trace it followed.
    let mut traces = std::collections::HashMap::new();
    for (g, p, result) in &findings {
        // The loop target is part of a liveness counterexample.
        let trace = serde_json::to_vec(&(&result.output.trace, result.output.loop_to))?;
        let id = git.hash_object(&trace)?[..12].to_owned();
        traces.insert((g.id.clone(), p.name.clone()), id);
    }
    let trace_of = |group: &str, promise: &str| traces.get(&(group.to_owned(), promise.to_owned()));
    // Each violation's replay schedule, beside its spec: the steps a test drives the code through.
    // They are written only once the report is, so the two never disagree.
    let mut schedules = std::collections::HashMap::new();
    for (g, p, result) in &findings {
        let (Some(trace), Some(id)) = (&result.output.trace, trace_of(&g.id, &p.name)) else {
            continue;
        };
        if let Some(s) = super::schedule::build(g, &p.name, id, trace, result.output.loop_to) {
            let path = root.join(&g.id).join(format!("{}.schedule.json", p.name));
            schedules.insert((g.id.clone(), p.name.clone()), (path, s));
        }
    }
    // The reported groups' replays only: another group's are its own business.
    let replays: Vec<&super::Replay> = map
        .replays
        .iter()
        .filter(|r| groups.iter().any(|g| g.id == r.group))
        .collect();
    let replay = |group: &str, promise: &str| {
        let id = trace_of(group, promise)?;
        replays
            .iter()
            .copied()
            .find(|r| r.group == group && r.promise == promise && &r.trace == id)
    };
    for (i, r) in replays.iter().enumerate() {
        // A replay from before trace ids matches nothing.
        if r.trace.is_empty() {
            println!(
                "stale replay ignored: {} in {} has no trace id",
                r.promise, r.group
            );
            continue;
        }
        let same =
            |o: &&super::Replay| o.group == r.group && o.promise == r.promise && o.trace == r.trace;
        ensure!(
            !replays[..i].iter().any(same),
            "two replays of {} in {} (trace {}): keep one",
            r.promise,
            r.group,
            r.trace
        );
        if trace_of(&r.group, &r.promise) != Some(&r.trace) {
            println!(
                "stale replay ignored: {} in {} (trace {}) is no longer a violation with that trace",
                r.promise, r.group, r.trace
            );
        }
    }
    // A violation the real code did not reproduce is a model error, not a finding.
    let (findings, refuted): (Vec<_>, Vec<_>) = findings
        .into_iter()
        .partition(|(g, p, _)| replay(&g.id, &p.name).is_none_or(|r| r.reproduced));
    for c in configs {
        if !results[&c.key()].valid_for(c) {
            errors.push((c, &results[&c.key()]));
        }
    }
    // The line under the title becomes the page's fact pills (see assets/scripts/header.js).
    let mut md = format!(
        "# PR model check\n\n{}...{} · sha {} · checker: {} · {} · {} · {} · {}\n",
        map.base,
        map.head,
        map.head,
        version.trim(),
        plural(groups.len(), "group"),
        plural(configs.len(), "configuration"),
        plural(findings.len(), "violation"),
        plural(errors.len() + refuted.len(), "run without a verdict"),
    );
    let main_of = |group: &Group, promise: &str| {
        configs.iter().find(|c| {
            c.group == group.id
                && matches!(&c.kind, ConfigKind::Main { promise: q } if q == promise)
        })
    };
    // A pass in a group whose guards change nothing says nothing: `fv check` rejects the group.
    let ignored = results::guards_ignored(configs, |c| results.get(&c.key()));
    let passes = |c: &Config| {
        let r = &results[&c.key()];
        r.valid_for(c) && r.exit == 0 && !ignored.contains(&c.group.as_str())
    };
    let main = || {
        configs
            .iter()
            .filter(|c| matches!(c.kind, ConfigKind::Main { .. }))
    };
    let held = main().filter(|c| passes(c)).count();
    let unverified = main()
        .filter(|c| !results[&c.key()].valid_for(c) || (results[&c.key()].exit == 0 && !passes(c)))
        .count()
        + refuted.len();
    let critical = findings
        .iter()
        .filter(|(_, p, _)| p.severity == crate::findings::Severity::Critical)
        .count();
    let missing = format!(
        "{unverified} {} no verdict yet.",
        if unverified == 1 {
            "promise has"
        } else {
            "promises have"
        }
    );
    let mut headline = match (findings.len(), critical) {
        // Missing verdicts lead: the check is not finished.
        (0, _) if unverified > 0 => format!("{missing} None of the others is violated."),
        (0, _) => "No promise is violated.".to_owned(),
        (n, 0) => format!(
            "{n} {} violated, all low.",
            if n == 1 { "promise is" } else { "promises are" }
        ),
        (n, c) => format!(
            "{n} {} violated, {c} critical.",
            if n == 1 { "promise is" } else { "promises are" }
        ),
    };
    if unverified > 0 && !findings.is_empty() {
        headline = format!("{headline} {missing}");
    }

    // Verdict: every promise, worst first, with its model and state count.
    let _ = writeln!(
        md,
        "\n## Verdict\n\n**{headline}** {held} {} at the bounds below. The CLI wrote each model's processes, steps, transactions and locks from the code; the model wrote the state, the effects and the promise formulas.\n",
        if held == 1 {
            "promise holds"
        } else {
            "promises hold"
        }
    );
    md.push_str("| Promise | Result | States |\n| --- | --- | --- |\n");
    let mut verdicts: Vec<(usize, String)> = Vec::new();
    for group in groups {
        let text = fs::read_to_string(root.join(group.spec())).unwrap_or_default();
        let added = skeleton::added_promises(&skeleton::regions(&text).1);
        for p in group.promises.iter().chain(&added) {
            let Some(c) = main_of(group, &p.name) else {
                continue;
            };
            let result = &results[&c.key()];
            let (rank, verdict) = if !result.valid_for(c) {
                (1, no_verdict(result).to_owned())
            } else if result.exit == 0 && ignored.contains(&group.id.as_str()) {
                (
                    1,
                    "⚠ no verdict: no guards-off run broke a promise".to_owned(),
                )
            } else if result.exit == 0 {
                (2, "✓ holds".to_owned())
            } else if replay(&group.id, &p.name).is_some_and(|r| !r.reproduced) {
                (1, "⚠ model error: the real code holds".to_owned())
            } else {
                (
                    0,
                    format!("✗ violated, {}", p.severity.label().to_ascii_lowercase()),
                )
            };
            let states = result
                .output
                .distinct
                .map_or_else(|| "—".to_owned(), |n| n.to_string());
            verdicts.push((
                rank,
                format!(
                    "| `{}` · {}<br>{} | {verdict} | {states} |\n",
                    p.name,
                    group.id,
                    cell(&p.text)
                ),
            ));
        }
    }
    verdicts.sort_by_key(|(rank, _)| *rank);
    for (_, row) in verdicts {
        md.push_str(&row);
    }
    md.push('\n');
    for group in groups {
        let runs: Vec<String> = group
            .processes
            .iter()
            .map(|p| {
                let name = super::short_symbol(&p.source.cite.symbol);
                let retry = if p.retries > 0 {
                    format!(", {} retry", p.retries)
                } else {
                    String::new()
                };
                format!("{} × `{name}`{retry}", p.copies)
            })
            .collect();
        let clock = if group.timestamps.is_empty() {
            ""
        } else {
            ", a clock of 3 ticks"
        };
        let _ = writeln!(
            md,
            "{}: {}{clock}, and any step can fail and roll back.  ",
            group.id,
            runs.join(", ")
        );
    }

    // One section per violation: the story, the steps, the outcome, a fix.
    for (index, (group, p, result)) in findings.iter().enumerate() {
        let _ = writeln!(
            md,
            "\n## Finding {}: {} in {}\n\n**{}** {}\n",
            index + 1,
            p.name,
            group.id,
            p.severity.label().to_ascii_lowercase(),
            p.text
        );
        let _ = writeln!(
            md,
            "{}\n",
            slot("tell what happens in one paragraph, in the code's own words, citing path:line")
        );
        let _ = writeln!(
            md,
            "{}\n",
            match replay(&group.id, &p.name) {
                // The replay lives in a scratch worktree, so it is no code citation at head.
                Some(r) => format!(
                    "**Reproduced** in the real code by {} (`{}`).",
                    r.test, r.command
                ),
                None => format!(
                    "**Model only:** no run of the real code has followed this trace (`trace {}`) yet.",
                    trace_of(&group.id, &p.name).map_or("", String::as_str)
                ),
            }
        );
        if let Some(trace) = &result.output.trace {
            trace_lanes(&mut md, group, trace);
        }
        match result.output.loop_to {
            Some(target) if target >= 0 => {
                let _ = writeln!(md, "\nThe trace then loops back to step {target}.");
            }
            Some(_) => md.push_str(
                "\nFrom the last step on, nothing more happens: the waiting step never runs.\n",
            ),
            None => {}
        }
        let _ = writeln!(
            md,
            "\n**Worst realistic outcome:** {}\n\n**Possible fix:** {}",
            slot(&format!(
                "the concrete worst outcome of {} in this codebase",
                p.name
            )),
            slot("a fix to consider, or why none is needed")
        );
    }

    // The models: what each runs and which code each action stands for.
    for group in groups {
        let roots: Vec<String> = group
            .processes
            .iter()
            .map(|p| super::short_symbol(&p.source.cite.symbol).to_owned())
            .collect();
        let _ = writeln!(md, "\n## Model {}: {}\n", group.id, roots.join(" and "));
        if let Some(reason) = &group.plan.oversize {
            let _ = writeln!(
                md,
                "**Large model ({} regions to fill).** {}\n",
                group.holes,
                reason.trim()
            );
        }
        let promises: Vec<String> = group
            .promises
            .iter()
            .map(|p| format!("`{}`", p.name))
            .collect();
        let _ = writeln!(
            md,
            "It checks {} over every interleaving of these processes. Each SQL statement is one atomic step, under READ COMMITTED; a transaction's writes become visible at its commit.\n",
            promises.join(", ")
        );
        md.push_str("Each process's steps in code order; a solid arrow takes a lock on the table, a dashed one writes it.\n\n");
        md.push_str(&flow_block(group));
        // One short table per process: each step by its function, and the code it stands for.
        for p in &group.processes {
            let root = super::root_of(p);
            let _ = writeln!(
                md,
                "\n**{root}**\n\n| Step | Code it stands for |\n| --- | --- |"
            );
            for a in group
                .actions
                .iter()
                .filter(|a| a.name.starts_with(&format!("{root}_")))
            {
                let at = format!("`{}:{}`", a.cite.path, a.cite.line);
                let (step, code) = match a.kind {
                    ActionKind::Begin => ("begin".to_owned(), at),
                    ActionKind::Commit => ("commit".to_owned(), at),
                    ActionKind::Step => (
                        super::short_symbol(&a.cite.symbol).to_owned(),
                        format!("{at} {}", cell(&gist(&a.what))),
                    ),
                };
                let _ = writeln!(md, "| {step} | {code} |");
            }
        }
    }

    // Mutations: guards switched off, and whether a promise caught it.
    md.push_str("\n## Mutations\n\nEach mutation switches a model's guards off to show its checks can fail: a safety promise loses the locks and rechecks, `Terminates` loses the lock timeouts. When a model has mutations and none breaks its promise, nothing shows its guards matter, and its passes have no verdict. A model with no guards has no mutations.\n\n");
    for group in groups {
        // Two steps can share one lock or timeout site: list each site once.
        let mut sites: Vec<(&str, &str, usize)> = group
            .guards
            .iter()
            .map(|g| (g.kind, g.cite.path.as_str(), g.cite.line))
            .collect();
        sites.sort_unstable();
        sites.dedup();
        let count = |kind: &str, word: &str| {
            let n = sites.iter().filter(|s| s.0 == kind).count();
            (n > 0).then(|| plural(n, word))
        };
        let kinds: Vec<String> = [
            count("lock", "lock"),
            count("recheck", "recheck"),
            count("timeout", "lock timeout"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !kinds.is_empty() {
            let _ = writeln!(md, "**{}** switches off {}:\n", group.id, kinds.join(", "));
            for (kind, path, line) in &sites {
                let _ = writeln!(md, "- {kind} `{path}:{line}`");
            }
            md.push('\n');
        }
    }
    md.push_str("\n| Promise | Model | Result | Trace |\n| --- | --- | --- | --- |\n");
    for c in configs {
        let ConfigKind::Mutation { promise } = &c.kind else {
            continue;
        };
        let result = &results[&c.key()];
        let (caught, trace) = if !result.valid_for(c) {
            (no_verdict(result).to_owned(), "—".to_owned())
        } else if result.exit == 0 {
            ("⚠ still holds".to_owned(), "—".to_owned())
        } else {
            (
                "✓ breaks".to_owned(),
                result
                    .output
                    .trace
                    .as_ref()
                    .map_or_else(|| "—".to_owned(), |t| format!("{} steps", t.len())),
            )
        };
        let _ = writeln!(md, "| `{promise}` | {} | {caught} | {trace} |", c.group);
    }
    for group in &ignored {
        let _ = writeln!(
            md,
            "\n**No verdict for {group}'s passes:** no guards-off run produced a valid violation, so nothing shows its guards matter. The table above gives each guards-off run's result: one that held means its promise still held with those guards off; for one without a verdict, see why it has none."
        );
    }
    // Runs stopped at a limit have no verdict yet; the other invalid runs are model errors.
    let (stopped, broken): (Vec<_>, Vec<_>) =
        errors.iter().partition(|(_, r)| r.output.status == "limit");
    if !stopped.is_empty() {
        md.push_str("\n## No verdict\n\nThese runs stopped at a limit before a verdict. Never drop the promise.\n\n");
        for (c, result) in &stopped {
            let reason = result
                .output
                .message
                .as_deref()
                .and_then(|m| m.split(':').next())
                .unwrap_or("stopped at a limit");
            // More memory is not the fix for a memory stop: the same cap stops the rerun.
            let fix = if reason.contains(" MB") {
                "make the model smaller"
            } else {
                "rerun with a larger `OVERVIEW_ME_FV_SECONDS` if the group's state counts are small, else make the model smaller"
            };
            let _ = writeln!(md, "- `{}`: {reason}; {fix}.", c.key());
        }
    }
    if !broken.is_empty() || !refuted.is_empty() {
        md.push_str("\n## Model errors\n\n");
        for (group, p, _) in &refuted {
            let r = replay(&group.id, &p.name).expect("refuted by a replay");
            let _ = writeln!(
                md,
                "- `{}` in {} is violated in the model, but {} (`{}`) drove the real code through its trace and the promise held: the model is wrong until its fills match the code.",
                p.name, group.id, r.test, r.command
            );
        }
        for (c, result) in &broken {
            let _ = writeln!(
                md,
                "- `{}` exited {} with status `{}`{}.",
                c.key(),
                result.exit,
                result.output.status,
                result
                    .output
                    .name
                    .as_ref()
                    .map_or_else(String::new, |n| format!(" and check `{n}`"))
            );
        }
    }

    md.push_str("\n## Assumptions and not checked\n\n### The model trusts\n\n- Locks are per table: a lock on one row is modelled as blocking every row of that table. An UPDATE or DELETE locks its table until commit, and a step takes all its locks when it starts.\n- A failure rolls back the open transaction; a job with retries restarts from its first step.\n- Postgres resolves lock cycles itself, so only a holder that never commits keeps a waiter waiting.\n");
    for a in map.assumptions.iter().filter(|a| a.applies_to(groups)) {
        let _ = writeln!(md, "- {} {}", a.text, citations([&a.cite]));
    }
    md.push_str("\n### Not checked\n\n- Interleavings beyond the bounds above: a pass covers the model at those bounds, not the running system.\n- Processes in files the PR did not change: a writer there that races with the changed code is not a candidate.\n- A lock timeout inside a savepoint rolls back the whole transaction in the model; in the code only the savepoint rolls back.\n");
    for group in groups {
        for p in &group.omitted {
            let _ = writeln!(
                md,
                "- `{}` ({}) also writes {}'s tables; it was not modelled.",
                p.source.cite.symbol,
                citations([&p.source.cite]),
                group.id
            );
        }
    }

    md.push_str("\n## Rerun\n\nRun the checks again through `fv check`, which caps each run's time and memory (set `OVERVIEW_ME_FV_MEMORY_MB` to at most half the free memory):\n\n```sh\n");
    let map_path = shell_quote(&fs::canonicalize(root)?.join("fv-map.json"));
    let _ = writeln!(
        md,
        "OVERVIEW_ME_FV_MEMORY_MB=3000 overview-me fv check {map_path}{}",
        // A report of chosen groups reruns those groups only.
        only.iter()
            .map(|g| format!(" --group {g}"))
            .collect::<String>()
    );
    md.push_str("```\n");
    // A group folder must be a real folder: a symlink would send schedules into another run.
    for (path, _) in schedules.values() {
        if let Some(dir) = path.parent()
            && fs::symlink_metadata(dir).is_ok_and(|m| !m.is_dir())
        {
            anyhow::bail!(
                "{} is not a folder: refusing to write its schedules",
                dir.display()
            );
        }
    }
    let report = root.join("report.md");
    let mut out = OpenOptions::new()
        .write(true)
        .create(true)
        .create_new(!fresh)
        .truncate(fresh)
        .open(&report)
        .with_context(|| format!("opening {} (use --fresh to overwrite)", report.display()))?;
    out.write_all(md.as_bytes())?;
    // Schedules of traces that no longer exist go, in every group folder, dropped groups
    // included (only the reported ones with --group); the current ones replace them.
    let group_dir = |e: &fs::DirEntry| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        e.file_type().is_ok_and(|t| t.is_dir())
            && name
                .strip_prefix('g')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let reported =
        |e: &fs::DirEntry| only.is_empty() || only.iter().any(|g| e.file_name() == g.as_str());
    for sub in fs::read_dir(root)?
        .flatten()
        .filter(group_dir)
        .filter(reported)
    {
        for entry in fs::read_dir(sub.path())?.flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .ends_with(".schedule.json")
            {
                fs::remove_file(entry.path())?;
            }
        }
    }
    for (path, schedule) in schedules.values() {
        super::write_json(path, schedule)?;
    }
    println!("Wrote {}", report.display());
    let unplayed = findings
        .iter()
        .filter(|(g, p, _)| replay(&g.id, &p.name).is_none())
        .count();
    if unplayed > 0 {
        println!(
            "replays: {unplayed} of {} violations not replayed in the real code",
            findings.len()
        );
        for (g, p, _) in findings
            .iter()
            .filter(|(g, p, _)| replay(&g.id, &p.name).is_none())
        {
            println!(
                "  {} in {}: trace {}, schedule {}",
                p.name,
                g.id,
                trace_of(&g.id, &p.name).map_or("", String::as_str),
                schedules
                    .get(&(g.id.clone(), p.name.clone()))
                    .map_or_else(String::new, |(path, _)| path.display().to_string())
            );
        }
    }
    println!(
        "slots: {} to fill (search for \"{SLOT}\")",
        md.matches(SLOT).count()
    );
    println!("overview-me page {}", shell_quote(&report));
    Ok(())
}

/// The result chip of a run that says nothing about the code.
fn no_verdict(result: &Verdict) -> &'static str {
    if result.output.status == "limit" {
        "⚠ no verdict: stopped at a limit"
    } else {
        "⚠ model error"
    }
}
