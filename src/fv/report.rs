//! Render the deterministic results and the slots for prose into a standalone overview.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context, Result};

use super::detect::Scan;
use super::results::{Results, Verdict};
use super::{Catalogue, Config, FvMap, Kind, Promise, Source, configs, constants_for};
use crate::git::Git;

fn promise_verdict(p: &Promise, map: &FvMap, config: &Config, result: &Verdict) -> &'static str {
    if !result.valid_for(map, config) {
        "model error"
    } else if result.exit == 0 {
        "pass"
    } else if result.output.name.as_deref() == Some(&p.name) {
        "violation"
    } else {
        "no verdict before violation"
    }
}

fn cell(value: &str) -> String {
    value.replace('|', "\\|").replace(['\r', '\n'], " ")
}

fn quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\"'\"'"))
}

pub(super) fn render(
    git: &Git,
    root: &Path,
    catalogue: &Catalogue,
    scan: &Scan,
    map: &FvMap,
    fresh: bool,
) -> Result<()> {
    let (version, results) = Results::load(git, root, map)?;
    let configs = configs(map);
    let mut findings = Vec::new();
    let mut errors = Vec::new();
    let mut rows = [String::new(), String::new()];
    for config in &configs {
        let result = &results[&config.key()];
        if !result.valid_for(map, config) {
            errors.push((config, result));
        }
        if config.kind == Kind::Mutation {
            continue;
        }
        for p in map
            .promises
            .iter()
            .filter(|p| p.group == config.group && p.module == config.module())
        {
            let verdict = promise_verdict(p, map, config, result);
            let i = usize::from(p.source == Source::Added);
            let _ = writeln!(
                rows[i],
                "| {} | {} | {} | {verdict} | {} |",
                p.name,
                p.module,
                p.group,
                p.severity.as_str()
            );
            if verdict == "violation" {
                findings.push((p, result));
            }
        }
    }
    let mut md = format!(
        "# PR model check\n\n{} groups, {} checked configurations, {} violations, {} model errors.\n\nBase `{}` · sha {} · catalogue {} · {}\n",
        map.groups.len(),
        configs.len(),
        findings.len(),
        errors.len(),
        map.base,
        map.head,
        map.catalogue,
        version.trim(),
    );
    const TABLE: &str =
        "| Promise | Module | Group | Verdict | Severity |\n| --- | --- | --- | --- | --- |\n";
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
        for (n, (p, result)) in findings.iter().enumerate() {
            let n = n + 1;
            let actions = result
                .output
                .trace
                .iter()
                .flatten()
                .map(|s| s.action.as_deref().unwrap_or("Initial state"))
                .collect::<Vec<_>>()
                .join(" → ");
            let _ = writeln!(
                md,
                "{n}. **{}** in `{}/{}` ({})\n\n   Checker steps: {}.\n\n   <!-- fill: trace story {n} in the code's terms, describing what each numbered step does and citing head lines -->\n\n   <!-- fill: worst realistic outcome for {} -->\n",
                p.name,
                p.group,
                p.module,
                p.severity.as_str(),
                actions,
                p.name,
            );
        }
    }
    md.push_str("\n## Actions and code\n\n| Group | Module | Action | Code at head |\n| --- | --- | --- | --- |\n");
    for a in &map.actions {
        let cites = a
            .cites
            .iter()
            .map(|c| format!("`{}:{}`", cell(&c.path), c.line))
            .collect::<Vec<_>>()
            .join(", ");
        let cites = if cites.is_empty() {
            "No detection cited"
        } else {
            &cites
        };
        let _ = writeln!(md, "| {} | {} | {} | {cites} |", a.group, a.module, a.name);
    }
    md.push_str("\n## Mutations\n\n| Configuration | Promise to break | Expected exit | Actual exit | Result |\n| --- | --- | --- | --- | --- |\n");
    let mut mutations = 0;
    for c in configs.iter().filter(|c| c.kind == Kind::Mutation) {
        mutations += 1;
        let result = &results[&c.key()];
        let _ = writeln!(
            md,
            "| `{}` | {} | {} | {} | {} |",
            c.key(),
            c.breaks.as_deref().unwrap_or_default(),
            c.expect.unwrap_or_default(),
            result.exit,
            if result.valid_for(map, c) {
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
    md.push_str("\n## Bounds and state counts\n\nA pass covers the reachable states of the model at these bounds. A violation stops the check before it can give a verdict for any remaining promises in that configuration.\n\n| Configuration | Constants | Distinct | Generated | Seconds |\n| --- | --- | --- | --- | --- |\n");
    for c in &configs {
        let result = &results[&c.key()];
        let bounds = if c.module().starts_with("Added") {
            "See added configuration".to_owned()
        } else {
            let module = catalogue.module(c.module())?;
            let mut constants = constants_for(map, c);
            if let Some(mutation) = module
                .mutation
                .as_ref()
                .filter(|_| c.kind == Kind::Mutation)
            {
                constants.extend(mutation.constants.iter().map(|(k, &v)| (k.as_str(), v)));
            }
            constants
                .iter()
                .map(|(k, v)| format!("`{k} = {v}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let count = |n: Option<u64>| n.map_or_else(|| "—".to_owned(), |n| n.to_string());
        let _ = writeln!(
            md,
            "| `{}` | {bounds} | {} | {} | {:.3} |",
            c.key(),
            count(result.output.distinct),
            count(result.output.generated),
            result.seconds
        );
    }
    md.push_str("\n## Assumptions\n\n");
    if map.assumptions.is_empty() {
        md.push_str("See the model scope and omissions below.\n");
    }
    for (n, a) in map.assumptions.iter().enumerate() {
        let n = n + 1;
        let _ = writeln!(md, "{n}. {}\n", a.text);
        if !a.worst.trim().is_empty() {
            let _ = writeln!(md, "   {}\n", a.worst);
        }
        let _ = writeln!(
            md,
            "   <!-- fill: explain assumption {n} against the code and the worst outcome if it is false -->\n"
        );
    }
    let mut overrides = map
        .constants
        .iter()
        .filter_map(|c| Some((c, c.adjustment.as_ref()?)))
        .peekable();
    if overrides.peek().is_some() {
        md.push_str("\n## Overrides (model judgement)\n\n");
        for (c, o) in overrides {
            let _ = writeln!(
                md,
                "- `{}/{}.{}` uses `{}` (detected `{}`). {} `{}:{}`",
                c.group, c.module, c.name, o.value, c.value, o.reason, o.cite.path, o.cite.line
            );
        }
    }
    md.push_str("\n## What was not checked\n\n- Catalogue checks cover selected concurrency steps. They leave out application execution, other interleavings outside the bounds, and patterns the scanner did not detect.\n");
    for group in &map.groups {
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
                        || m.actions.values().any(|p| p.contains(&hit.pattern))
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
    for c in &configs {
        let dir = quote(&fs::canonicalize(root.join(&c.group))?);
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
    Ok(())
}
