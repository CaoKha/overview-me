//! Render the deterministic results and the slots for prose into a standalone overview.

use std::collections::BTreeSet;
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

fn trace_table(md: &mut String, group: &Group, trace: &[TraceStep]) {
    md.push_str(
        "| Step | Action | Code at head | Variables changed |\n| --- | --- | --- | --- |\n",
    );
    let mut previous = None;
    for (index, step) in trace.iter().enumerate() {
        let label = step.action.as_deref().unwrap_or(if index == 0 {
            "Initial state"
        } else {
            "Unlabelled step"
        });
        let action = label.split(['(', ' ', '[']).next().unwrap_or(label);
        // Failure and timeout steps belong to their process; cite the step they interrupt.
        let cites = group
            .actions
            .iter()
            .find(|a| a.name == action)
            .map_or_else(String::new, |a| citations([&a.cite]));
        let code = if cites.is_empty() { "—" } else { &cites };
        let changed = state_changes(previous, &step.state);
        let _ = writeln!(
            md,
            "| {} | {} | {code} | {changed} |",
            index + 1,
            cell(label)
        );
        previous = Some(&step.state);
    }
}

fn state_changes(previous: Option<&Value>, state: &Value) -> String {
    let old = previous.and_then(Value::as_object);
    let value = |v: Option<&Value>| {
        v.map_or_else(
            || "—".to_owned(),
            |v| {
                let value = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                format!("`{}`", cell(&value))
            },
        )
    };
    let change = |before, after| {
        if previous.is_none() {
            value(after)
        } else {
            format!("{} → {}", value(before), value(after))
        }
    };
    if let Some(new) = state.as_object() {
        // The skeleton's own bookkeeping repeats the Action column; show the model's state.
        let names: BTreeSet<_> = new
            .keys()
            .chain(old.into_iter().flat_map(|s| s.keys()))
            .filter(|n| !matches!(n.as_str(), "pc" | "holder" | "tries" | "txStart"))
            .collect();
        let changes: Vec<_> = names
            .into_iter()
            .filter_map(|name| {
                let before = old.and_then(|s| s.get(name));
                let after = new.get(name);
                (before != after).then(|| format!("`{}` {}", cell(name), change(before, after)))
            })
            .collect();
        if !changes.is_empty() {
            return changes.join(", ");
        }
    } else if previous != Some(state) {
        return change(previous, Some(state));
    }
    "—".to_owned()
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
    let mut rows = [String::new(), String::new()];
    for group in groups {
        let text = fs::read_to_string(root.join(group.spec()))?;
        let added = skeleton::added_promises(&skeleton::regions(&text).1);
        for (i, promises) in [&group.promises, &added].into_iter().enumerate() {
            for p in promises {
                let Some(config) = configs.iter().find(|c| {
                    c.group == group.id
                        && matches!(&c.kind, ConfigKind::Main { promise } if *promise == p.name)
                }) else {
                    continue;
                };
                let result = &results[&config.key()];
                let verdict = if !result.valid_for(config) {
                    "model error"
                } else if result.exit == 0 {
                    "pass"
                } else {
                    "violation"
                };
                let _ = writeln!(
                    rows[i],
                    "| {} | {} | {verdict} | {} | {} |",
                    p.name,
                    group.id,
                    p.severity.label().to_ascii_lowercase(),
                    cell(&p.text)
                );
                if verdict == "violation" {
                    findings.push((group, p.clone(), result));
                }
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
    const TABLE: &str = "| Promise | Group | Verdict | Severity | Promise text |\n| --- | --- | --- | --- | --- |\n";
    md.push_str("\n## Verdicts\n\nThe CLI wrote each spec's processes, steps, transactions, locks and guards from the code; the model wrote the state, the effect of each step and the promise formulas.\n\n");
    if rows[0].is_empty() {
        md.push_str("No promise applies to the detected code.\n");
    } else {
        md.push_str(TABLE);
        md.push_str(&rows[0]);
    }
    if !rows[1].is_empty() {
        md.push_str(
            "\n## Added promises\n\nThe model added these; they are outside the suggested set.\n\n",
        );
        md.push_str(TABLE);
        md.push_str(&rows[1]);
    }
    if !findings.is_empty() {
        md.push_str("\n## Counterexamples\n\n");
        for (index, (group, p, result)) in findings.iter().enumerate() {
            let n = index + 1;
            let _ = writeln!(
                md,
                "### {n}. {} in `{}` ({})\n",
                p.name,
                group.id,
                p.severity.label().to_ascii_lowercase()
            );
            if let Some(trace) = &result.output.trace {
                trace_table(&mut md, group, trace);
            }
            // `loopTo` is a 0-based trace index; -1 means the last state repeats forever.
            match result.output.loop_to {
                Some(target) if target >= 0 => {
                    let _ = writeln!(md, "\nThe trace loops back to step {}.", target + 1);
                }
                Some(_) => md.push_str(
                    "\nFrom the last step on, nothing more happens: the waiting step never runs.\n",
                ),
                None => {}
            }
            let reading = slot("read this table in one paragraph in the code's own words");
            let outcome = slot(&format!(
                "give the concrete worst outcome of {} in this codebase",
                p.name
            ));
            let _ = writeln!(md, "\n{reading}\n\n{outcome}\n");
        }
    }
    md.push_str(
        "\n## Processes and steps\n\n| Group | Action | Code at head |\n| --- | --- | --- |\n",
    );
    for group in groups {
        for a in &group.actions {
            let _ = writeln!(
                md,
                "| {} | {} | {} |",
                group.id,
                a.name,
                citations([&a.cite])
            );
        }
    }
    md.push_str("\n## Guards and mutations\n\nEach mutation switches every guard of its group off and checks one promise. A group whose mutations all pass has a model that ignores its guards: a model error, not a pass.\n\n| Configuration | Result |\n| --- | --- |\n");
    let mut mutations = 0;
    for c in configs {
        let ConfigKind::Mutation { promise } = &c.kind else {
            continue;
        };
        mutations += 1;
        let result = &results[&c.key()];
        let outcome = match (result.valid_for(c), result.exit) {
            (false, _) => "model error".to_owned(),
            (true, 0) => format!("{promise} still holds"),
            (true, _) => format!("breaks {promise}"),
        };
        let _ = writeln!(md, "| `{}` | {outcome} |", c.key());
    }
    if mutations == 0 {
        md.push_str("| None: no guard detected | |\n");
    }
    for group in results::guards_ignored(configs, |c| results.get(&c.key())) {
        let _ = writeln!(
            md,
            "\n**Model error in {group}:** switching every guard off breaks no promise."
        );
    }
    for group in groups {
        for g in &group.guards {
            let _ = writeln!(md, "- `{}`: {} at {}", g.name, g.kind, citations([&g.cite]));
        }
    }
    if !errors.is_empty() {
        md.push_str("\n## Model errors\n\n");
        for (c, result) in errors {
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
