//! `fv ci`: recheck every living model in `fv/` against the current commit.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;

use anyhow::{Context, Result, bail};

use super::living::{Model, module_name};
use super::{
    ConfigKind, FvMap, OldAction, PrevGroup, build, carry_fills, configs, lock_file, remap_plan,
    report, results, root_map, skeleton, validate,
};
use crate::git::Git;
use crate::rules::Rules;

/// One model's outcome.
enum Outcome {
    /// Every promise holds, or is violated and accepted.
    Holds { holds: usize, accepted: usize },
    /// What the checks found: regressions and errors fail the run; promises without a verdict
    /// only warn.
    Findings {
        /// Promises violated now that are not accepted.
        regressions: Vec<String>,
        /// Checks that say nothing about the code: the model is wrong.
        errors: Vec<String>,
        /// Promises with no verdict: a run stopped at a limit.
        open: Vec<String>,
    },
    /// The plan no longer fits the code: refresh the model.
    OutOfDate(String),
    /// The model could not be checked at all: broken files, missing history, a checker failure.
    Broken(String),
}

impl Outcome {
    fn fails(&self) -> bool {
        match self {
            Self::Findings {
                regressions,
                errors,
                ..
            } => !regressions.is_empty() || !errors.is_empty(),
            Self::Broken(_) => true,
            Self::Holds { .. } | Self::OutOfDate(_) => false,
        }
    }
}

struct Row {
    name: String,
    outcome: Outcome,
    /// Steps whose code changed since the model was verified; `None` when that is unknown.
    stale: Option<Vec<String>>,
}

pub(super) fn run(git: &Git, rules: &Rules, fail_stale: bool) -> Result<bool> {
    let head = git.rev("HEAD")?;
    // Models as committed at HEAD: an uncommitted waiver or fill does not change the verdict.
    let mut names: Vec<String> = git
        .run(&["ls-tree", "-r", "--name-only", &head, "--", "fv"])?
        .lines()
        .filter_map(|p| p.strip_prefix("fv/")?.strip_suffix("/model.json"))
        .filter(|n| !n.contains('/'))
        .map(str::to_owned)
        .collect();
    names.sort();
    let mut rows = Vec::new();
    for name in names {
        // One model's failure never stops the others or the summary.
        let (outcome, stale) = match check_model(git, rules, &head, &name) {
            Ok(done) => done,
            Err(e) => (Outcome::Broken(format!("{e:#}")), None),
        };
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
    let failed = rows.iter().any(|r| {
        r.outcome.fails()
            || (fail_stale
                && (matches!(r.outcome, Outcome::OutOfDate(_))
                    || r.stale.as_ref().is_none_or(|s| !s.is_empty())))
    });
    Ok(!failed)
}

fn check_model(
    git: &Git,
    rules: &Rules,
    head: &str,
    name: &str,
) -> Result<(Outcome, Option<Vec<String>>)> {
    let model_text = git
        .show(head, &format!("fv/{name}/model.json"))
        .with_context(|| format!("fv/{name}/model.json is not in {head}"))?;
    let model: Model = serde_json::from_str(&model_text)
        .with_context(|| format!("reading fv/{name}/model.json"))?;
    if model.name != name {
        bail!("fv/{name}/model.json names the model {:?}", model.name);
    }
    if model.origins.is_empty() {
        return Ok((
            Outcome::OutOfDate(
                "made before overview-me saved process origins: run `overview-me fv adopt --update` once"
                    .to_owned(),
            ),
            None,
        ));
    }
    for (what, rev) in [("base", &model.base), ("verifiedAt", &model.verified_at)] {
        if git.rev(rev).is_err() {
            bail!(
                "its {what} commit {rev} is not here: check out the full history (fetch-depth: 0); after a squash merge, run `overview-me fv adopt --update` on the merged code"
            );
        }
    }
    let module = module_name(name);
    let spec = git
        .show(head, &format!("fv/{name}/{module}.tla"))
        .with_context(|| format!("fv/{name}/{module}.tla is not in {head}"))?;
    // The spec as adopted must hold a fill for every action and the state: a truncated or
    // edited file is broken, not out of date.
    let (_, committed) = skeleton::regions(&spec);
    let empty: Vec<&str> = model
        .cites
        .keys()
        .map(String::as_str)
        // A transaction's begin is written by the CLI and has no fill.
        .filter(|a| action_kind(a) != "begin")
        .chain(["state"])
        .filter(|r| !committed.get(*r).is_some_and(|b| skeleton::filled(b)))
        .collect();
    if !empty.is_empty() {
        bail!(
            "fv/{name}/{module}.tla lacks fills it was adopted with: {}",
            empty.join(", ")
        );
    }
    let changes = crate::facts::changed_head_lines(git, &model.verified_at, head)?;

    // The group that now holds every planned process, found by their own files and functions,
    // through any file renames since verifiedAt.
    let origins: BTreeMap<String, String> = model
        .origins
        .iter()
        .map(|(root, origin)| {
            let moved = origin
                .split_once("::")
                .and_then(|(path, function)| {
                    Some(format!("{}::{function}", changes.renamed(path)?))
                })
                .unwrap_or_else(|| origin.clone());
            (root.clone(), moved)
        })
        .collect();
    let holds_all = |g: &&super::Group| {
        origins
            .values()
            .all(|o| g.candidates.iter().any(|c| &c.origin == o))
    };
    // The changes since the model's base seed its processes; when they no longer reach them (a
    // revert of the original edit), look at the whole tree instead.
    let mut base = model.base.clone();
    let mut fresh = build(git, rules, &base, head, &[])?;
    if !fresh.iter().any(|g| holds_all(&g)) {
        base = git
            .run(&["hash-object", "-t", "tree", "/dev/null"])?
            .trim()
            .to_owned();
        fresh = build(git, rules, &base, head, &[])?;
    }
    let Some(group) = fresh.iter().find(holds_all) else {
        let missing: Vec<&str> = origins
            .values()
            .filter(|o| {
                !fresh
                    .iter()
                    .any(|g| g.candidates.iter().any(|c| &c.origin == *o))
            })
            .map(String::as_str)
            .collect();
        return Ok((
            Outcome::OutOfDate(if missing.is_empty() {
                "its processes are no longer in one group".to_owned()
            } else {
                format!("{} is gone", missing.join(", "))
            }),
            None,
        ));
    };
    let prev = PrevGroup {
        id: model.group.clone(),
        candidates: origins
            .iter()
            .map(|(root, origin)| (root.clone(), origin.clone(), Vec::new()))
            .collect(),
    };
    let Some(plan) = remap_plan(&model.plan, &prev, group) else {
        return Ok((
            Outcome::OutOfDate("a planned process is gone".to_owned()),
            None,
        ));
    };
    let roots = root_map(&prev, group);
    let groups = build(git, rules, &base, head, std::slice::from_ref(&plan))?;
    let group = groups
        .into_iter()
        .find(|g| g.id == plan.group)
        .context("the planned group is gone")?;

    // The committed fills follow the code they cite to the actions the code makes now; those
    // whose code or statements changed since verifiedAt are stale.
    let old_actions: Vec<OldAction> = model
        .cites
        .iter()
        .filter_map(|(action, ranges)| {
            let ranges: Vec<(String, usize, usize)> =
                ranges.iter().filter_map(|r| parse_range(r)).collect();
            let (path, line, _) = ranges.first()?.clone();
            Some(OldAction {
                name: action.clone(),
                // Found from the name's process prefix.
                process: String::new(),
                kind: action_kind(action).to_owned(),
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
            Some(stale),
        ));
    }

    // One run per model at a time, across worktrees that share this store: from writing the
    // spec to reading its verdicts.
    let ci = git.store()?.join("ci");
    fs::create_dir_all(&ci)?;
    let _lock = lock_file(&ci.join(format!("{name}.lock")), true)?;
    let ws = ci.join(name);
    fs::create_dir_all(ws.join(&group.id))?;
    fs::write(
        ws.join(group.spec()),
        skeleton::fill(&group.skeleton, &carried.fills),
    )?;
    let map = FvMap {
        base: model.base.clone(),
        head: head.to_owned(),
        assumptions: model.assumptions.clone(),
        also: Vec::new(),
        plans: vec![plan.clone()],
        replays: Vec::new(),
    };
    let problems = validate(git, &ws, std::slice::from_ref(&group), &map)?;
    if !problems.is_empty() {
        return Ok((Outcome::OutOfDate(problems.join("; ")), Some(stale)));
    }
    let configs = configs(&ws, std::slice::from_ref(&group))?;

    // Every promise the model was adopted with is checked: none may silently drop out.
    let checked: BTreeSet<&str> = configs
        .iter()
        .filter_map(|c| match &c.kind {
            ConfigKind::Main { promise } => Some(promise.as_str()),
            ConfigKind::Mutation { .. } => None,
        })
        .collect();
    let missing: Vec<&str> = model
        .plan
        .promises
        .iter()
        .chain(&model.added)
        .map(String::as_str)
        .filter(|p| !checked.contains(p))
        .collect();
    if !missing.is_empty() {
        return Ok((
            Outcome::Findings {
                regressions: Vec::new(),
                errors: vec![format!("no longer checked: {}", missing.join(", "))],
                open: Vec::new(),
            },
            Some(stale),
        ));
    }

    results::check(git, &ws, &configs, false)?;
    let (_, verdicts, _) = results::load(git, &ws, &configs)?;
    let (mut regressions, mut errors, mut open) = (Vec::new(), Vec::new(), Vec::new());
    let (mut holds, mut accepted) = (0, 0);
    for c in &configs {
        let ConfigKind::Main { promise } = &c.kind else {
            continue;
        };
        let v = &verdicts[&c.key()];
        if v.output.status == "limit" {
            open.push(promise.clone());
        } else if !v.valid_for(c) {
            errors.push(format!("{promise}: the check gave no valid result"));
        } else if v.exit == 0 {
            holds += 1;
        } else {
            // A trace the real code already failed to follow is the model's error, waiver or not.
            let trace = report::trace_id(git, v)?;
            let refuted = model
                .replays
                .iter()
                .any(|r| &r.promise == promise && r.trace == trace && !r.reproduced);
            if refuted {
                errors.push(format!(
                    "{promise}: a replay showed the real code does not follow this trace"
                ));
            } else if model.accepted.contains_key(promise) {
                accepted += 1;
            } else {
                regressions.push(promise.clone());
            }
        }
    }
    // The guards-off runs: a model none of whose finished mutations breaks a promise ignores its
    // guards; a mutation stopped at a limit or without a valid result says so on its own.
    let (mut broke, mut held, mut unfinished) = (false, false, false);
    for c in configs
        .iter()
        .filter(|c| matches!(c.kind, ConfigKind::Mutation { .. }))
    {
        let v = &verdicts[&c.key()];
        if v.output.status == "limit" {
            open.push(format!("{} (guards off)", c.key()));
            unfinished = true;
        } else if !v.valid_for(c) {
            errors.push(format!(
                "{}: the guards-off check gave no valid result",
                c.key()
            ));
            unfinished = true;
        } else if v.exit != 0 {
            broke = true;
        } else {
            held = true;
        }
    }
    // Judged on the guards-off runs alone: a main run's limit must not hide it.
    if held && !broke && !unfinished {
        errors.push("no guards-off run broke a promise: the effects ignore the guards".to_owned());
    }
    let outcome = if regressions.is_empty() && errors.is_empty() && open.is_empty() {
        Outcome::Holds { holds, accepted }
    } else {
        Outcome::Findings {
            regressions,
            errors,
            open,
        }
    };
    Ok((outcome, Some(stale)))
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

/// Text for a table cell: no pipes or line breaks to break the row.
fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\n', '\r'], " ")
}

fn summary(rows: &[Row], head: &str) -> String {
    let mut md = format!("## Living models at {}\n\n", &head[..10.min(head.len())]);
    if rows.is_empty() {
        md.push_str("No models in `fv/`. Keep one with `overview-me fv adopt`.\n");
        return md;
    }
    md.push_str("| Model | Result | Stale steps |\n| --- | --- | --- |\n");
    for r in rows {
        let result = match &r.outcome {
            Outcome::Holds { holds, accepted } if *accepted > 0 => format!(
                "✓ {holds} hold, {accepted} accepted {}",
                if *accepted == 1 {
                    "violation"
                } else {
                    "violations"
                }
            ),
            Outcome::Holds { holds, .. } => format!("✓ {holds} hold"),
            Outcome::Findings {
                regressions,
                errors,
                open,
            } => {
                let mut parts = Vec::new();
                if !regressions.is_empty() {
                    parts.push(format!("✗ regression: {}", regressions.join(", ")));
                }
                if !errors.is_empty() {
                    parts.push(format!("✗ model error: {}", errors.join("; ")));
                }
                if !open.is_empty() {
                    parts.push(format!("⚠ no verdict: {}", open.join(", ")));
                }
                parts.join("; ")
            }
            Outcome::OutOfDate(why) => format!("⚠ out of date: {why}"),
            Outcome::Broken(why) => format!("✗ not checked: {why}"),
        };
        let stale = match &r.stale {
            None => "unknown".to_owned(),
            Some(s) if s.is_empty() => "none".to_owned(),
            Some(s) => s
                .iter()
                .map(|s| format!("`{}`", cell(s)))
                .collect::<Vec<_>>()
                .join(", "),
        };
        let _ = writeln!(md, "| `{}` | {} | {stale} |", cell(&r.name), cell(&result));
    }
    md.push('\n');
    if rows.iter().any(|r| {
        r.stale.as_ref().is_some_and(|s| !s.is_empty())
            || matches!(r.outcome, Outcome::OutOfDate(_))
    }) {
        md.push_str("A stale or out-of-date model needs its fills refreshed in this change: run the fv-overview skill on it, then `overview-me fv adopt --update`.\n");
    }
    md
}
