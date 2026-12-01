//! `fv ci`: recheck every living model in `fv/` against the current commit.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

use super::living::Model;
use super::{
    ConfigKind, FvMap, OldAction, PrevGroup, build, carry_fills, configs, read_json, remap_plan,
    results, skeleton, validate,
};
use crate::git::Git;
use crate::rules::Rules;

/// One model's outcome.
enum Outcome {
    /// Every promise holds, or is violated and accepted.
    Holds { promises: usize, accepted: usize },
    /// A promise that held at adoption is violated now.
    Regression(Vec<String>),
    /// The checks say nothing about the code: the model is wrong.
    ModelError(String),
    /// A promise has no verdict (a limit).
    NoVerdict(Vec<String>),
    /// The plan no longer fits the code: a process or statement changed or is gone.
    OutOfDate(String),
}

struct Row {
    name: String,
    outcome: Outcome,
    /// Steps whose cited code changed since the model was verified.
    stale: Vec<String>,
}

pub(super) fn run(git: &Git, rules: &Rules, fail_stale: bool) -> Result<bool> {
    let top = PathBuf::from(git.run(&["rev-parse", "--show-toplevel"])?.trim());
    let head = git.rev("HEAD")?;
    let mut names: Vec<String> = fs::read_dir(top.join("fv"))
        .map(|d| {
            d.flatten()
                .filter(|e| e.path().join("model.json").is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut rows = Vec::new();
    for name in names {
        let model: Model = read_json(&top.join("fv").join(&name).join("model.json"))?;
        let (outcome, stale) = check_model(git, rules, &top, &head, &model)
            .unwrap_or_else(|e| (Outcome::OutOfDate(format!("{e:#}")), Vec::new()));
        rows.push(Row {
            name,
            outcome,
            stale,
        });
    }
    let md = summary(&rows, &head);
    print!("{md}");
    if let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY") {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)?;
        f.write_all(md.as_bytes())?;
    }
    let failed = rows.iter().any(|r| match r.outcome {
        Outcome::Regression(_) | Outcome::ModelError(_) => true,
        Outcome::OutOfDate(_) => fail_stale,
        Outcome::NoVerdict(_) | Outcome::Holds { .. } => fail_stale && !r.stale.is_empty(),
    });
    Ok(!failed)
}

fn check_model(
    git: &Git,
    rules: &Rules,
    top: &std::path::Path,
    head: &str,
    model: &Model,
) -> Result<(Outcome, Vec<String>)> {
    // The group that now holds every planned process, found by their own files and functions.
    // ponytail: extracts base..HEAD, so a long-lived model scans every change since its base;
    // build from the plan's processes alone if that gets slow.
    let fresh = build(git, rules, &model.base, head, &[])?;
    let wanted: Vec<&String> = model.origins.values().collect();
    let Some(group) = fresh.iter().find(|g| {
        wanted
            .iter()
            .all(|o| g.candidates.iter().any(|c| &c.origin == *o))
    }) else {
        let missing: Vec<&str> = wanted
            .iter()
            .filter(|o| {
                !fresh
                    .iter()
                    .any(|g| g.candidates.iter().any(|c| c.origin == ***o))
            })
            .map(|o| o.as_str())
            .collect();
        return Ok((
            Outcome::OutOfDate(if missing.is_empty() {
                "its processes are no longer in one group".to_owned()
            } else {
                format!("{} is gone", missing.join(", "))
            }),
            Vec::new(),
        ));
    };
    let prev = PrevGroup {
        id: model.group.clone(),
        candidates: model
            .origins
            .iter()
            .map(|(root, origin)| (root.clone(), origin.clone(), Vec::new()))
            .collect(),
    };
    let Some(plan) = remap_plan(&model.plan, &prev, group) else {
        return Ok((
            Outcome::OutOfDate("a planned process is gone".to_owned()),
            Vec::new(),
        ));
    };
    let roots = super::root_map(&prev, group);
    let groups = build(git, rules, &model.base, head, std::slice::from_ref(&plan))?;
    let group = groups
        .into_iter()
        .find(|g| g.id == plan.group)
        .context("the planned group is gone")?;

    // The committed fills, on the skeleton the code makes now, in a workspace kept between runs
    // so unchanged models reuse their results.
    let module = super::living::module_name(&model.name);
    let spec = fs::read_to_string(
        top.join("fv")
            .join(&model.name)
            .join(format!("{module}.tla")),
    )
    .with_context(|| format!("fv/{}/{module}.tla", model.name))?;
    // The committed fills follow the code they cite to the actions the code makes now; those
    // whose code or statements changed since `verifiedAt` are stale.
    let changes = crate::facts::changed_head_lines(git, &model.verified_at, head)?;
    let old_actions: Vec<OldAction> = model
        .cites
        .iter()
        .filter_map(|(name, ranges)| {
            let ranges: Vec<(String, usize, usize)> =
                ranges.iter().filter_map(|r| parse_range(r)).collect();
            let (path, line, _) = ranges.first()?.clone();
            Some(OldAction {
                name: name.clone(),
                kind: action_kind(name).to_owned(),
                path,
                line,
                ranges,
            })
        })
        .collect();
    let old_roots: BTreeSet<String> = model.origins.keys().cloned().collect();
    let carried = carry_fills(
        skeleton::regions(&spec).1,
        &old_actions,
        &old_roots,
        &roots,
        &group,
        &changes,
    );
    let ws = git.store()?.join("ci").join(&model.name);
    fs::create_dir_all(ws.join(&group.id))?;
    fs::write(
        ws.join(group.spec()),
        skeleton::fill(&group.skeleton, &carried.fills),
    )?;
    let stale: Vec<String> = group
        .actions
        .iter()
        .filter(|a| carried.stale.contains(&a.name))
        .map(|a| format!("{}:{}", a.cite.path, a.cite.line))
        .collect();
    if !carried.lost.is_empty() {
        return Ok((
            Outcome::OutOfDate(format!(
                "fills with no place in the rebuilt model: {}",
                carried.lost.join(", ")
            )),
            stale,
        ));
    }

    let map = FvMap {
        base: model.base.clone(),
        head: head.to_owned(),
        assumptions: model.assumptions.clone(),
        also: Vec::new(),
        plans: vec![plan],
        replays: Vec::new(),
    };
    let problems = validate(git, &ws, std::slice::from_ref(&group), &map)?;
    if !problems.is_empty() {
        return Ok((Outcome::OutOfDate(problems.join("; ")), stale));
    }
    let configs = configs(&ws, std::slice::from_ref(&group))?;
    results::check(git, &ws, &configs, false)?;
    let (_, verdicts, _) = results::load(git, &ws, &configs)?;
    if configs
        .iter()
        .any(|c| matches!(c.kind, ConfigKind::Mutation { .. }))
        && !results::guards_ignored(&configs, |c| verdicts.get(&c.key())).is_empty()
    {
        return Ok((
            Outcome::ModelError("no guards-off run broke a promise".to_owned()),
            stale,
        ));
    }
    let (mut broken, mut open, mut errors, mut promises, mut accepted) =
        (Vec::new(), Vec::new(), Vec::new(), 0, 0);
    for c in &configs {
        let ConfigKind::Main { promise } = &c.kind else {
            continue;
        };
        promises += 1;
        let v = &verdicts[&c.key()];
        if v.output.status == "limit" {
            open.push(promise.clone());
        } else if !v.valid_for(c) {
            errors.push(promise.clone());
        } else if v.exit != 0 {
            if model.accepted.contains_key(promise) {
                accepted += 1;
            } else {
                broken.push(promise.clone());
            }
        }
    }
    let outcome = if !errors.is_empty() {
        Outcome::ModelError(format!("no valid result for {}", errors.join(", ")))
    } else if !broken.is_empty() {
        Outcome::Regression(broken)
    } else if !open.is_empty() {
        Outcome::NoVerdict(open)
    } else {
        Outcome::Holds { promises, accepted }
    };
    Ok((outcome, stale))
}

fn summary(rows: &[Row], head: &str) -> String {
    let mut md = format!("## Living models at {}\n\n", &head[..10.min(head.len())]);
    if rows.is_empty() {
        md.push_str("No models in `fv/`. Keep one with `overview-me fv adopt`.\n");
        return md;
    }
    md.push_str("| Model | Result | Stale steps |\n| --- | --- | --- |\n");
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for r in rows {
        let (key, result) = match &r.outcome {
            Outcome::Holds { promises, accepted } => (
                "holds",
                if *accepted > 0 {
                    format!(
                        "✓ {} hold, {accepted} accepted {}",
                        promises - accepted,
                        if *accepted == 1 {
                            "violation"
                        } else {
                            "violations"
                        }
                    )
                } else {
                    format!("✓ {promises} hold")
                },
            ),
            Outcome::Regression(p) => ("regression", format!("✗ regression: {}", p.join(", "))),
            Outcome::ModelError(why) => ("model error", format!("✗ model error: {why}")),
            Outcome::NoVerdict(p) => ("no verdict", format!("⚠ no verdict: {}", p.join(", "))),
            Outcome::OutOfDate(why) => ("out of date", format!("⚠ out of date: {why}")),
        };
        *counts.entry(key).or_default() += 1;
        let stale = if r.stale.is_empty() {
            "none".to_owned()
        } else {
            r.stale
                .iter()
                .map(|s| format!("`{s}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let _ = writeln!(md, "| `{}` | {result} | {stale} |", r.name);
    }
    md.push('\n');
    if rows
        .iter()
        .any(|r| !r.stale.is_empty() || matches!(r.outcome, Outcome::OutOfDate(_)))
    {
        md.push_str("A stale or out-of-date model needs its fills refreshed in this change: run the fv-overview skill on it, then `overview-me fv adopt --update`.\n");
    }
    md
}

/// `path:12` or `path:12-20` as (path, first line, last line).
fn parse_range(range: &str) -> Option<(String, usize, usize)> {
    let (path, lines) = range.rsplit_once(':')?;
    let (a, b) = lines.split_once('-').unwrap_or((lines, lines));
    Some((path.to_owned(), a.parse().ok()?, b.parse().ok()?))
}

/// An action's kind from its generated name: `job_begin1`, `job_commit1`, else a step.
fn action_kind(name: &str) -> &'static str {
    let tail = name.rsplit('_').next().unwrap_or_default();
    let numbered = |word: &str| {
        tail.strip_prefix(word)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    if numbered("begin") {
        "begin"
    } else if numbered("commit") {
        "commit"
    } else {
        "step"
    }
}
