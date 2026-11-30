//! Render the deterministic results and the slots for prose into a standalone overview.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::Value;

use super::results::{self, TraceStep};
use super::skeleton::{self, Promise};
use super::{Cite, Config, ConfigKind, FvMap, Group, shell_quote};
use crate::git::Git;
use crate::render::{SLOT, slot};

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
fn split_top<'a>(s: &'a str, sep: &str) -> Vec<&'a str> {
    let (mut depth, mut quoted, mut start, mut out) = (0i32, false, 0, Vec::new());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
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
fn entries(text: &str) -> Option<Vec<(&str, &str)>> {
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

/// The file and line of a cite, for a lane cell: `close-trades-at-price.ts:54`.
fn short(c: &Cite) -> String {
    format!(
        "{}:{}",
        c.path.rsplit('/').next().unwrap_or(&c.path),
        c.line
    )
}

/// A counterexample as lanes: one column per process copy, one row per step, and the model
/// variables the step changed. The last row, where the promise breaks, is marked ✗.
fn trace_lanes(md: &mut String, group: &Group, trace: &[TraceStep]) {
    let Some(first) = trace.first().and_then(|s| s.state.as_object()) else {
        return;
    };
    let pc = first.get("pc").map(text).unwrap_or_default();
    let keys: Vec<&str> = entries(&pc)
        .map(|e| e.into_iter().map(|(k, _)| k).collect())
        .unwrap_or_default();
    let start: Vec<String> = first
        .iter()
        .filter(|(k, _)| !BOOKKEEPING.contains(&k.as_str()))
        .map(|(k, v)| {
            let v = text(v);
            match entries(&v) {
                Some(e) if !e.is_empty() && e.windows(2).all(|w| w[0].1 == w[1].1) => {
                    format!("`{k}` `{}` for each", cell(e[0].1))
                }
                _ => format!("`{k}` `{}`", cell(&v)),
            }
        })
        .collect();
    let _ = writeln!(md, "Start: {}.\n", start.join(", "));
    let ticks = trace.iter().any(|s| s.action.as_deref() == Some("Tick"));
    let mut head: Vec<String> = keys.iter().map(|k| who(k, &keys)).collect();
    if ticks {
        head.push("clock".to_owned());
    }
    let _ = writeln!(md, "| # | {} | Changes |", head.join(" | "));
    let _ = writeln!(md, "|---|{}---|", "---|".repeat(head.len()));
    let last = trace.len().saturating_sub(2);
    for (i, pair) in trace.windows(2).enumerate() {
        let (before, after) = (&pair[0].state, &pair[1].state);
        let action = pair[1].action.as_deref().unwrap_or("step");
        let action = action.split(['(', ' ', '[']).next().unwrap_or(action);
        let (pc_before, pc_after) = (
            before.get("pc").map(text).unwrap_or_default(),
            after.get("pc").map(text).unwrap_or_default(),
        );
        // The lane: the process whose program counter moved, or the clock.
        let lane = entries(&pc_before)
            .zip(entries(&pc_after))
            .and_then(|(b, a)| b.iter().zip(&a).position(|(x, y)| x.1 != y.1));
        let known = group.actions.iter().find(|a| a.name == action);
        let words = if action == "Tick" {
            "time passes".to_owned()
        } else if action.ends_with("_fail") {
            "fails, rolls back".to_owned()
        } else if action.ends_with("_timeout") {
            "lock wait times out, rolls back".to_owned()
        } else {
            known.map_or_else(
                || action.to_owned(),
                |a| format!("{} · {}", a.what, short(&a.cite)),
            )
        };
        let mut cells = vec![String::new(); head.len()];
        let column = if action == "Tick" {
            (ticks).then(|| head.len() - 1)
        } else {
            lane
        };
        if let Some(c) = column {
            cells[c] = cell(&words);
        }
        let mut changes = Vec::new();
        if let (Some(b), Some(a)) = (before.as_object(), after.as_object()) {
            for (k, new) in a
                .iter()
                .filter(|(k, _)| !BOOKKEEPING.contains(&k.as_str()) && k.as_str() != "clock")
            {
                let (old, new) = (b.get(k).map(text).unwrap_or_default(), text(new));
                if old == new {
                    continue;
                }
                match (entries(&old), entries(&new)) {
                    (Some(o), Some(n)) if o.len() == n.len() => {
                        for ((key, ov), (_, nv)) in o.iter().zip(&n).filter(|(x, y)| x.1 != y.1) {
                            changes.push(format!(
                                "`{k}[{}]` {} → {}",
                                who(key, &keys),
                                cell(ov),
                                cell(nv)
                            ));
                        }
                    }
                    _ => changes.push(format!("`{k}` {} → {}", cell(&old), cell(&new))),
                }
            }
        }
        let _ = writeln!(
            md,
            "| {}{} | {} | {} |",
            if i == last { "✗ " } else { "" },
            i + 1,
            cells.join(" | "),
            changes.join(", ")
        );
    }
}

pub(super) fn render(
    git: &Git,
    root: &Path,
    groups: &[Group],
    configs: &[Config],
    map: &FvMap,
    fresh: bool,
) -> Result<()> {
    let (version, results, timings) = results::load(git, root, configs)?;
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
    for c in configs {
        if !results[&c.key()].valid_for(c) {
            errors.push((c, &results[&c.key()]));
        }
    }
    // The line under the title becomes the page's fact pills (see assets/scripts/header.js).
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut md = format!(
        "# PR model check\n\n{}...{} · sha {} · checker: {} · {} · {} · {} · {}\n",
        map.base,
        map.head,
        map.head,
        version.trim(),
        plural(groups.len(), "group", "groups"),
        plural(configs.len(), "configuration", "configurations"),
        plural(findings.len(), "violation", "violations"),
        plural(errors.len(), "model error", "model errors"),
    );
    let held = configs
        .iter()
        .filter(|c| matches!(c.kind, ConfigKind::Main { .. }) && results[&c.key()].exit == 0)
        .count();
    let critical = findings
        .iter()
        .filter(|(_, p, _)| p.severity == crate::findings::Severity::Critical)
        .count();
    let headline = match (findings.len(), critical) {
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
    let _ = writeln!(
        md,
        "\n## Verdict\n\n**{headline}** {held} {} at the bounds below. With its guards switched off, each model must break a promise, so a pass is not vacuous. The CLI wrote each model's processes, steps, transactions and locks from the code; the model wrote the state, the effects and the promise formulas.\n",
        if held == 1 {
            "promise holds"
        } else {
            "promises hold"
        }
    );
    md.push_str(
        "| Promise | Model | Result | Severity | Guards off |\n| --- | --- | --- | --- | --- |\n",
    );
    let mut verdicts: Vec<(usize, String)> = Vec::new();
    for group in groups {
        for c in configs.iter().filter(|c| c.group == group.id) {
            let ConfigKind::Main { promise } = &c.kind else {
                continue;
            };
            let result = &results[&c.key()];
            let Some(p) = group
                .promises
                .iter()
                .find(|p| &p.name == promise)
                .cloned()
                .or_else(|| {
                    let text = fs::read_to_string(root.join(group.spec())).ok()?;
                    skeleton::added_promises(&skeleton::regions(&text).1)
                        .into_iter()
                        .find(|p| &p.name == promise)
                })
            else {
                continue;
            };
            let (rank, verdict) = if !result.valid_for(c) {
                (1, "⚠ model error")
            } else if result.exit == 0 {
                (2, "✓ holds")
            } else {
                (0, "✗ violated")
            };
            let off = configs
                .iter()
                .find(|m| {
                    m.group == group.id
                        && matches!(&m.kind, ConfigKind::Mutation { promise: q } if q == promise)
                })
                .map_or("—", |m| {
                    if results[&m.key()].exit != 0 {
                        "✓ breaks"
                    } else {
                        "⚠ still holds"
                    }
                });
            verdicts.push((
                rank,
                format!(
                    "| {} | {} | {verdict} | {} | {off} |\n",
                    p.name,
                    group.id,
                    p.severity.label().to_ascii_lowercase()
                ),
            ));
        }
    }
    verdicts.sort_by_key(|(rank, _)| *rank);
    for (_, row) in verdicts {
        md.push_str(&row);
    }
    if !findings.is_empty() {
        md.push_str("\n## Violations\n\n");
        for (group, p, _) in &findings {
            let reading = slot("tell the trace in one paragraph, in the code's own words");
            let outcome = slot(&format!(
                "give the concrete worst outcome of {} in this codebase",
                p.name
            ));
            let _ = writeln!(
                md,
                // A tight item (line breaks, no blank lines) so the page turns **severity** into a chip.
                "- **{}** {} in {}: {}  \n  {reading}  \n  Worst outcome: {outcome}",
                p.severity.label().to_ascii_lowercase(),
                p.name,
                group.id,
                p.text
            );
        }
    }
    for group in groups {
        let roots: Vec<String> = group
            .processes
            .iter()
            .map(|p| {
                p.source
                    .cite
                    .symbol
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        let _ = writeln!(md, "\n## Model {}: {}\n", group.id, roots.join(" and "));
        md.push_str("What it runs:\n\n");
        for p in &group.processes {
            let _ = writeln!(
                md,
                "- `{}` (`{}:{}`), {} {}{}: {} {}.",
                p.source.cite.symbol,
                p.source.cite.path,
                p.source.cite.line,
                p.copies,
                if p.copies == 1 {
                    "copy"
                } else {
                    "copies at once"
                },
                if p.retries > 0 {
                    format!(", {} retry", p.retries)
                } else {
                    String::new()
                },
                p.steps.len(),
                if p.steps.len() == 1 { "step" } else { "steps" }
            );
        }
        md.push_str("- Any step can fail and roll back its open transaction.\n");
        if !group.timestamps.is_empty() {
            md.push_str(
                "- A clock advances; rows are stamped with their transaction's start time.\n",
            );
        }
        md.push_str("\nPromises:\n\n");
        for p in &group.promises {
            let _ = writeln!(
                md,
                "- **{}** ({}): {}",
                p.name,
                p.severity.label().to_ascii_lowercase(),
                p.text
            );
        }
        for (_, p, result) in findings.iter().filter(|(g, _, _)| g.id == group.id) {
            let _ = writeln!(md, "\n### Counterexample: {} breaks\n", p.name);
            if let Some(trace) = &result.output.trace {
                trace_lanes(&mut md, group, trace);
            }
            // `loopTo` is a 0-based trace index; -1 means the last state repeats forever.
            match result.output.loop_to {
                Some(target) if target >= 0 => {
                    let _ = writeln!(md, "\nThe trace then loops back to step {target}.");
                }
                Some(_) => md.push_str(
                    "\nFrom the last step on, nothing more happens: the waiting step never runs.\n",
                ),
                None => {}
            }
        }
        let _ = writeln!(
            md,
            "\n### Steps and code\n\n| Step | What it does | Code at head |\n| --- | --- | --- |"
        );
        for a in &group.actions {
            let _ = writeln!(
                md,
                "| {} | {} | {} |",
                a.name,
                cell(&a.what),
                citations([&a.cite])
            );
        }
        for g in &group.guards {
            let _ = writeln!(
                md,
                "\nGuard `{}`: {} at {}",
                g.name,
                g.kind,
                citations([&g.cite])
            );
        }
    }
    if !errors.is_empty() {
        md.push_str("\n## Model errors\n\n");
        for (c, result) in &errors {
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
    md.push_str("\n## Bounds and state counts\n\nA pass covers the reachable states of the model at these bounds: the listed copies of each process, one retry where the code retries, and a clock of 3 ticks where rows are timestamped.\n\n| Configuration | Distinct | Generated | Seconds |\n| --- | --- | --- | --- |\n");
    for c in configs {
        let key = c.key();
        let result = &results[&key];
        let count = |n: Option<u64>| n.map_or_else(|| "—".to_owned(), |n| n.to_string());
        let _ = writeln!(
            md,
            "| `{key}` | {} | {} | {} |",
            count(result.output.distinct),
            count(result.output.generated),
            timings
                .get(&key)
                .map_or_else(|| "—".to_owned(), |s| format!("{s:.3}"))
        );
    }
    md.push_str("\n## Assumptions\n\n- Locks are per table: a lock on one row is modelled as blocking every row of that table. An UPDATE or DELETE locks its table until commit, and a step takes all its locks when it starts.\n- A failure rolls back the open transaction; a job with retries restarts from its first step.\n- Postgres resolves lock cycles itself, so only a holder that never commits keeps a waiter waiting.\n");
    for a in &map.assumptions {
        let _ = writeln!(md, "- {} {}", a.text, citations([&a.cite]));
    }
    md.push_str("\n## What was not checked\n\n- Code outside the groups below, interleavings beyond the bounds, and statements the scanner did not recognise.\n- Processes in files the PR did not change: a writer there that races with the changed code is not a candidate.\n- A lock timeout inside a savepoint rolls back the whole transaction in the model; in the code only the savepoint rolls back.\n");
    for group in groups {
        for p in &group.omitted {
            let _ = writeln!(
                md,
                "- Process `{}` in {} ({}): shares a table with this group; only the two partners that the PR changes most were modelled.",
                p.source.cite.symbol,
                group.id,
                citations([&p.source.cite])
            );
        }
    }
    md.push_str("\n## Rerun\n\nRun the checks again through `fv check`, which caps each run's time and memory (set `OVERVIEW_ME_FV_MEMORY_MB` to at most half the free memory):\n\n```sh\n");
    let map_path = shell_quote(&fs::canonicalize(root)?.join("fv-map.json"));
    let _ = writeln!(
        md,
        "OVERVIEW_ME_FV_MEMORY_MB=3000 overview-me fv check {map_path}"
    );
    md.push_str("```\n");
    let report = root.join("report.md");
    let mut out = OpenOptions::new()
        .write(true)
        .create(true)
        .create_new(!fresh)
        .truncate(fresh)
        .open(&report)
        .with_context(|| format!("opening {} (use --fresh to overwrite)", report.display()))?;
    out.write_all(md.as_bytes())?;
    println!("Wrote {}", report.display());
    println!(
        "slots: {} to fill (search for \"{SLOT}\")",
        md.matches(SLOT).count()
    );
    println!("overview-me page {}", shell_quote(&report));
    Ok(())
}
