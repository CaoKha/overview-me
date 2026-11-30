//! Render the deterministic results and the slots for prose into a standalone overview.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::Value;

use super::detect::Scan;
use super::results::{self, TraceStep};
use super::{Catalogue, Cite, FvMap, Model, Promise, Scalar, effective_constants, quote};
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

fn trace_table(md: &mut String, p: &Promise, model: &Model, trace: &[TraceStep]) {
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
        let cites = model
            .actions
            .iter()
            .find(|a| a.group == p.group && a.module == p.module && a.name == action)
            .map_or_else(String::new, |a| citations(&a.cites));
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
        let names: BTreeSet<_> = new
            .keys()
            .chain(old.into_iter().flat_map(|s| s.keys()))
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
    catalogue: &Catalogue,
    scan: &Scan,
    model: &Model,
    map: &FvMap,
    fresh: bool,
) -> Result<()> {
    let (version, results, timings) = results::load(git, root, catalogue, model, map)?;
    let mut findings = Vec::new();
    let mut errors = Vec::new();
    let mut rows = [String::new(), String::new()];
    for config in &model.configs {
        let result = &results[&config.key()];
        let valid = result.valid_for(catalogue, map, config);
        if !valid {
            errors.push((config, result));
        }
        if config.mutation.is_some() {
            continue;
        }
        let mut promises = Vec::new();
        if let Some(name) = config.promise() {
            let rule = &catalogue.module(config.module())?.promises[name];
            promises.push((
                Promise {
                    name: name.to_owned(),
                    module: config.module().to_owned(),
                    group: config.group.clone(),
                    severity: rule.severity,
                },
                rule.impact.as_str(),
            ));
        } else {
            promises.extend(
                map.added
                    .iter()
                    .filter(|p| p.group == config.group && p.module == config.module())
                    .map(|p| (p.clone(), "—")),
            );
        }
        for (p, impact) in promises {
            let verdict = if !valid {
                "model error"
            } else if result.exit == 0 {
                "pass"
            } else if result.output.name.as_deref() == Some(&p.name) {
                "violation"
            } else {
                "no verdict before violation"
            };
            let i = usize::from(p.module.starts_with("Added"));
            let _ = writeln!(
                rows[i],
                "| {} | {} | {} | {verdict} | {} | {} |",
                p.name,
                p.module,
                p.group,
                p.severity.label().to_ascii_lowercase(),
                cell(impact)
            );
            if verdict == "violation" {
                findings.push((p, result));
            }
        }
    }
    let mut md = format!(
        "# PR model check\n\n{} groups, {} checked configurations, {} violations, {} model errors.\n\nBase `{}` · sha {} · catalogue {} · {}\n",
        model.groups.len(),
        model.configs.len(),
        findings.len(),
        errors.len(),
        map.base,
        map.head,
        catalogue.version,
        version.trim(),
    );
    const TABLE: &str = "| Promise | Module | Group | Verdict | Severity | Impact if violated |\n| --- | --- | --- | --- | --- | --- |\n";
    md.push_str("\n## Verdicts\n\n");
    if rows[0].is_empty() {
        md.push_str("No catalogue module was triggered.\n");
    } else {
        md.push_str(TABLE);
        md.push_str(&rows[0]);
    }
    if !rows[1].is_empty() {
        md.push_str("\n## Added promises\n\nThese models and their results depend on the supplied TLA+ and configuration. They are outside the catalogue's determinism guarantee.\n\n");
        md.push_str(TABLE);
        md.push_str(&rows[1]);
    }
    if !findings.is_empty() {
        md.push_str("\n## Counterexamples\n\n");
        for (index, (p, result)) in findings.iter().enumerate() {
            let n = index + 1;
            let _ = writeln!(
                md,
                "### {n}. {} in `{}/{}` ({})\n",
                p.name,
                p.group,
                p.module,
                p.severity.label().to_ascii_lowercase()
            );
            if let Some(trace) = &result.output.trace {
                trace_table(&mut md, p, model, trace);
            }
            if let Some(target) = result.output.loop_to {
                let _ = writeln!(md, "\nThe trace loops back to step {}.", target + 1);
            }
            let reading = slot("read this table in one paragraph in the code's own words");
            let outcome = slot(&format!(
                "give the concrete worst outcome of {} in this codebase",
                p.name
            ));
            let _ = writeln!(md, "\n{reading}\n\n{outcome}\n");
        }
    }
    md.push_str("\n## Actions and code\n\n| Group | Module | Action | Code at head |\n| --- | --- | --- | --- |\n");
    for a in &model.actions {
        let cites = citations(&a.cites);
        let cites = if cites.is_empty() {
            "No detection cited"
        } else {
            &cites
        };
        let _ = writeln!(md, "| {} | {} | {} | {cites} |", a.group, a.module, a.name);
    }
    md.push_str("\n## Mutations\n\n| Configuration | Promise to break | Expected exit | Actual exit | Result |\n| --- | --- | --- | --- | --- |\n");
    let mut mutations = 0;
    for c in &model.configs {
        let Some(mutation) = c.mutation else { continue };
        mutations += 1;
        let result = &results[&c.key()];
        let module = catalogue.module(c.module())?;
        let _ = writeln!(
            md,
            "| `{}` | {} | {} | {} | {} |",
            c.key(),
            mutation.breaks,
            module.expected_exit(&mutation.breaks),
            result.exit,
            if result.valid_for(catalogue, map, c) {
                "failed as expected"
            } else {
                "model error"
            }
        );
    }
    if mutations == 0 {
        md.push_str("| None | | | | |\n");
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
    md.push_str("\n## Bounds and state counts\n\nA pass covers the reachable states of the model at these bounds. Each catalogue promise has its own configuration.\n\n| Configuration | Constants | Distinct | Generated | Seconds |\n| --- | --- | --- | --- | --- |\n");
    for c in &model.configs {
        let key = c.key();
        let result = &results[&key];
        let bounds = if c.module().starts_with("Added") {
            "See added configuration".to_owned()
        } else {
            effective_constants(model, c, catalogue.module(c.module())?, map)
                .iter()
                .map(|(k, v)| format!("`{k} = {v}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let count = |n: Option<u64>| n.map_or_else(|| "—".to_owned(), |n| n.to_string());
        let _ = writeln!(
            md,
            "| `{key}` | {bounds} | {} | {} | {} |",
            count(result.output.distinct),
            count(result.output.generated),
            timings
                .get(&key)
                .map_or_else(|| "—".to_owned(), |seconds| format!("{seconds:.3}"))
        );
    }
    md.push_str("\n## Assumptions\n\n");
    for group in &model.groups {
        for name in &group.modules {
            let assumptions = &catalogue.module(name)?.assumptions;
            let _ = writeln!(md, "- `{}/{name}`. {}", group.id, assumptions.join(" "));
        }
        let key = format!("{}/SettleOnce/SameTx", group.id);
        if model.constants.get(&key) == Some(&Scalar::Bool(true))
            && !map.overrides.contains_key(&key)
        {
            let sources: BTreeSet<_> = scan
                .evidence
                .iter()
                .filter(|h| h.pattern == "settle-tx-unknown" && group.files.contains(&h.cite.path))
                .map(|h| (&h.cite.path, &h.cite.symbol))
                .collect();
            for (path, symbol) in sources {
                let _ = writeln!(
                    md,
                    "- SameTx assumed TRUE: no transaction boundary around `{symbol}` in `{path}`; the caller's transaction is assumed. Override with a cite if this is wrong."
                );
            }
        }
    }
    for a in &map.assumptions {
        let _ = writeln!(md, "- {} {}", a.text, citations([&a.cite]));
    }
    if !map.overrides.is_empty() {
        md.push_str("\n## Overrides (model judgement)\n\n");
        for (key, o) in &map.overrides {
            let value = model.constants[key];
            let _ = writeln!(
                md,
                "- `{key}` uses `{}` (detected `{value}`). {} {}",
                Scalar::Bool(o.value),
                o.reason,
                citations([&o.cite])
            );
        }
    }
    md.push_str("\n## What was not checked\n\n- Catalogue checks cover selected concurrency steps. They leave out application execution, other interleavings outside the bounds, and patterns the scanner did not detect.\n");
    for group in &model.groups {
        if group.modules.is_empty() {
            let _ = writeln!(
                md,
                "- Group {} skipped by the catalogue (no module triggered). {}.",
                group.id,
                group.files.join(", ")
            );
        }
        for hit in scan
            .facts
            .detections
            .iter()
            .filter(|h| group.files.contains(&h.cite.path))
        {
            let covered = catalogue
                .modules
                .iter()
                .filter(|m| group.modules.contains(&m.name))
                .any(|m| {
                    m.triggers.contains(&hit.pattern)
                        || m.actions
                            .values()
                            .any(|a| a.evidence.patterns.contains(&hit.pattern))
                });
            if !covered {
                let _ = writeln!(
                    md,
                    "- {} detected at `{}:{}` in {} has no module that checks it.",
                    hit.pattern, hit.cite.path, hit.cite.line, group.id
                );
            }
        }
    }
    md.push_str("\n## Rerun\n\n```sh\n");
    let canonical_root = fs::canonicalize(root)?;
    for c in &model.configs {
        let dir = quote(&canonical_root.join(&c.group));
        let _ = writeln!(
            md,
            "(cd {dir} && everystate -json -workers auto -config {} {}.tla)",
            c.file,
            c.module()
        );
    }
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
    println!("overview-me page {}", quote(&report));
    Ok(())
}
