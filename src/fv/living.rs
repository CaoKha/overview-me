//! Living models: a group's plan and filled spec kept in the repo under `fv/<name>/`, so its
//! promises are checked again on every later change, not only on the PR that found them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Assumption, Config, ConfigKind, FvMap, Group, Plan, Replay, read_json, report, results,
    skeleton,
};
use crate::git::Git;

/// `fv/<name>/model.json`: everything a later run needs to rebuild and recheck the model.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Model {
    pub name: String,
    /// The overview-me version that generated the skeleton.
    pub generator: String,
    /// The everystate version that checked it.
    pub checker: String,
    /// The commits the model was extracted from and checked at. A fill whose cited code changed
    /// since `verifiedAt` is stale.
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    pub base: String,
    #[serde(rename = "verifiedAt")]
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    pub verified_at: String,
    /// The group the model came from in that run, such as `g1`.
    pub group: String,
    /// Processes, steps (stable statement ids), drops and the generated promises.
    pub plan: Plan,
    /// Each planned process's own file and function (`path::function`), by its name in the
    /// plan: how a later run finds it again.
    #[serde(default)]
    pub origins: BTreeMap<String, String>,
    /// Promises the model wrote itself in the spec's `added` region.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    /// The code each action stands for, by action name, as `path:start-end`: what a later run
    /// compares to find stale fills.
    #[serde(default)]
    pub cites: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub assumptions: Vec<Assumption>,
    /// Promises violated at `verifiedAt` that the team accepts, with why.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accepted: BTreeMap<String, String>,
    /// Promises no longer checked, with why. A promise leaves a model only this way.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub retired: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replays: Vec<Replay>,
}

/// Modules a spec may extend: a model must not take one of their names.
const STANDARD_MODULES: &[&str] = &[
    "Bags",
    "FiniteSets",
    "Integers",
    "Json",
    "Naturals",
    "Randomization",
    "Reals",
    "RealTime",
    "Sequences",
    "TLC",
    "TLCExt",
    "Toolbox",
];

/// A model name: lowercase words joined by dashes, starting with a letter.
fn valid_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.split('-').all(|w| {
            !w.is_empty()
                && w.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// `referral-settlement` as `ReferralSettlement`: the spec's module name.
pub(super) fn module_name(name: &str) -> String {
    name.split('-')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// `PROMISE=reason` pairs from `--accept` or `--retire`.
fn reasons(flag: &str, pairs: &[String]) -> Result<BTreeMap<String, String>> {
    pairs
        .iter()
        .map(|pair| {
            let (promise, why) = pair
                .split_once('=')
                .filter(|(p, why)| !p.trim().is_empty() && !why.trim().is_empty())
                .with_context(|| format!("--{flag} {pair}: write PROMISE=reason"))?;
            Ok((promise.trim().to_owned(), why.trim().to_owned()))
        })
        .collect()
}

/// Writes `contents` to a new, uniquely named temporary file beside `path`, never over an
/// existing file. The caller renames it into place once every file of the model is staged.
fn stage(path: &Path, contents: &[u8]) -> Result<PathBuf> {
    use std::io::Write;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    for n in 0.. {
        let tmp = path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(mut f) => {
                f.write_all(contents)?;
                f.sync_all()?;
                return Ok(tmp);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("writing {}", tmp.display())),
        }
    }
    unreachable!()
}

/// Copies everything under `from` into `to` except the top-level names in `skip`: nested folders
/// and symlinks (as links, never followed) included. Anything else it cannot keep stops the
/// adopt before the old model is touched.
fn copy_tree(from: &Path, to: &Path, skip: &[&str]) -> Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if skip.iter().any(|s| name.to_string_lossy() == *s) {
            continue;
        }
        let (src, dst) = (entry.path(), to.join(&name));
        let kind = fs::symlink_metadata(&src)?.file_type();
        if kind.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(fs::read_link(&src)?, &dst)?;
            #[cfg(not(unix))]
            anyhow::bail!("{}: cannot keep a symlink here", src.display());
        } else if kind.is_dir() {
            fs::create_dir_all(&dst)?;
            copy_tree(&src, &dst, &[])?;
        } else if kind.is_file() {
            fs::copy(&src, &dst)?;
        } else {
            anyhow::bail!(
                "{}: cannot keep this file; move it out of the model folder",
                src.display()
            );
        }
    }
    Ok(())
}

/// Finishes or undoes a swap an interrupted adopt left behind: a complete old generation is put
/// back if the folder is missing, and leftovers go.
fn recover(fv_root: &Path, name: &str) -> Result<()> {
    let (dir, prev, next) = (
        fv_root.join(name),
        fv_root.join(format!(".{name}.prev")),
        fv_root.join(format!(".{name}.next")),
    );
    if prev.exists() {
        if dir.exists() {
            fs::remove_dir_all(&prev)?;
        } else {
            fs::rename(&prev, &dir)?;
        }
    }
    if next.exists() {
        fs::remove_dir_all(&next)?;
    }
    Ok(())
}

pub(super) struct Adopt<'a> {
    pub name: &'a str,
    pub update: bool,
    pub accept: &'a [String],
    pub retire: &'a [String],
}

/// Writes `fv/<name>/` in the repo from a checked group. Refuses a model with a promise that
/// has no verdict, one whose guards-off runs show nothing, a violation the real code did not
/// reproduce, or a violation nobody accepted.
pub(super) fn adopt(
    git: &Git,
    root: &Path,
    group: &Group,
    configs: &[Config],
    map: &FvMap,
    args: &Adopt<'_>,
) -> Result<PathBuf> {
    ensure!(
        valid_name(args.name),
        "model name {:?}: use lowercase words joined by dashes, starting with a letter, such as referral-settlement",
        args.name
    );
    let module = module_name(args.name);
    let spec = fs::read_to_string(root.join(group.spec()))?;
    let extends: Vec<&str> = spec
        .lines()
        .find_map(|l| l.trim().strip_prefix("EXTENDS "))
        .map(|list| list.split(',').map(str::trim).collect())
        .unwrap_or_default();
    ensure!(
        !STANDARD_MODULES.contains(&module.as_str()) && !extends.contains(&module.as_str()),
        "model name {}: its module {module} is a standard TLA+ module; pick another name",
        args.name
    );
    let plan = map
        .plans
        .iter()
        .find(|p| p.group == group.id)
        .with_context(|| format!("the map has no plan for {}", group.id))?;
    let added: Vec<String> = skeleton::added_promises(&skeleton::regions(&spec).1)
        .into_iter()
        .map(|p| p.name)
        .collect();
    let promises: Vec<String> = group
        .promises
        .iter()
        .map(|p| p.name.clone())
        .chain(added.iter().cloned())
        .collect();

    // Every promise needs a verdict, and the guards must matter.
    let (checker, verdicts, _) = results::load(git, root, configs)?;
    let mut violated = BTreeSet::new();
    for c in configs {
        let ConfigKind::Main { promise } = &c.kind else {
            continue;
        };
        let v = &verdicts[&c.key()];
        ensure!(
            v.valid_for(c),
            "{promise} in {} has no verdict: run fv check until every promise has one",
            group.id
        );
        if v.exit == 0 {
            continue;
        }
        // A violation the real code did not follow is a model error, as fv render reports it.
        let trace = report::trace_id(git, v)?;
        let refuted = map.replays.iter().any(|r| {
            r.group == group.id && &r.promise == promise && r.trace == trace && !r.reproduced
        });
        ensure!(
            !refuted,
            "{promise} in {}: the real code did not follow its trace, so the model is wrong; fix its fills first",
            group.id
        );
        violated.insert(promise.clone());
    }
    if configs
        .iter()
        .any(|c| matches!(c.kind, ConfigKind::Mutation { .. }))
    {
        let ignored = results::guards_ignored(configs, |c| verdicts.get(&c.key()));
        ensure!(
            !ignored.contains(&group.id.as_str()),
            "{}: no guards-off run broke a promise, so the model cannot fail; fix its fills first",
            group.id
        );
    }

    let fv_root = PathBuf::from(git.run(&["rev-parse", "--show-toplevel"])?.trim()).join("fv");
    fs::create_dir_all(&fv_root)?;
    // Held from before the model is read until the new one is in place, so two adopts of one
    // model never both start from the same old state.
    let locks = git.store()?.join("locks");
    fs::create_dir_all(&locks)?;
    let _lock = super::lock_file(&locks.join(format!("adopt-{}.lock", args.name)), false)?;
    recover(&fv_root, args.name)?;
    let dir = fv_root.join(args.name);
    let model_path = dir.join("model.json");
    let old: Option<Model> = if model_path.exists() {
        ensure!(
            args.update,
            "{} exists: pass --update to replace it",
            dir.display()
        );
        Some(read_json(&model_path)?)
    } else {
        ensure!(
            !args.update,
            "{} has no model.json: adopt it without --update first",
            dir.display()
        );
        None
    };

    // Acceptances hold only for promises violated now: a fixed promise loses its waiver.
    let accepting = reasons("accept", args.accept)?;
    for promise in accepting.keys() {
        ensure!(
            violated.contains(promise),
            "--accept {promise}: it is not violated in {}",
            group.id
        );
    }
    let mut accepted: BTreeMap<String, String> =
        old.as_ref().map(|m| m.accepted.clone()).unwrap_or_default();
    accepted.extend(accepting);
    accepted.retain(|p, _| violated.contains(p));
    let unaccepted: Vec<&str> = violated
        .iter()
        .filter(|p| !accepted.contains_key(*p))
        .map(String::as_str)
        .collect();
    if !unaccepted.is_empty() {
        bail!(
            "violated, not accepted: {}. Fix the code, or pass --accept <promise>=<why> for each one the team accepts",
            unaccepted.join(", ")
        );
    }

    // A promise leaves only by being retired in the update that removes it.
    let retiring = reasons("retire", args.retire)?;
    let before: BTreeSet<String> = old
        .as_ref()
        .map(|m| m.plan.promises.iter().chain(&m.added).cloned().collect())
        .unwrap_or_default();
    for promise in retiring.keys() {
        ensure!(
            before.contains(promise) && !promises.contains(promise),
            "--retire {promise}: retire only a promise this update removes from the model"
        );
    }
    for gone in before.iter().filter(|p| !promises.contains(p)) {
        ensure!(
            retiring.contains_key(gone),
            "{gone} is no longer in the model: pass --retire {gone}=<why> to drop it"
        );
    }
    let mut retired = old.as_ref().map(|m| m.retired.clone()).unwrap_or_default();
    retired.extend(retiring);
    // A promise that comes back is checked again.
    retired.retain(|p, _| !promises.contains(p));

    // Saved with stable statement ids, whatever form the map used.
    let mut plan = plan.clone();
    let stable: BTreeMap<String, String> = group
        .candidates
        .iter()
        .flat_map(|c| {
            c.statements
                .iter()
                .enumerate()
                .map(move |(k, s)| (format!("{}#{}", c.root, k + 1), s.id.clone()))
        })
        .collect();
    let normal = |id: &String| stable.get(id).cloned().unwrap_or_else(|| id.clone());
    for p in &mut plan.processes {
        for step in &mut p.steps {
            *step = step.iter().map(normal).collect();
        }
        p.dropped = p
            .dropped
            .iter()
            .map(|(id, why)| (normal(id), why.clone()))
            .collect();
    }
    plan.group = args.name.to_owned();
    let cites = group
        .actions
        .iter()
        .map(|a| {
            let range = |path: &str, from: usize, to: usize| {
                if to > from {
                    format!("{path}:{from}-{to}")
                } else {
                    format!("{path}:{from}")
                }
            };
            let all = std::iter::once(range(&a.cite.path, a.cite.line, a.end))
                .chain(a.parts.iter().map(|(p, f, t)| range(p, *f, *t)))
                .collect();
            (a.name.clone(), all)
        })
        .collect();
    let model = Model {
        name: args.name.to_owned(),
        generator: env!("CARGO_PKG_VERSION").to_owned(),
        checker: checker.trim().to_owned(),
        base: map.base.clone(),
        verified_at: map.head.clone(),
        group: group.id.clone(),
        origins: plan
            .processes
            .iter()
            .filter_map(|p| {
                let c = group.candidates.iter().find(|c| c.root == p.root)?;
                Some((p.root.clone(), c.origin.clone()))
            })
            .collect(),
        plan,
        added,
        cites,
        assumptions: map.assumptions.clone(),
        accepted,
        retired,
        replays: map
            .replays
            .iter()
            .filter(|r| r.group == group.id)
            .map(|r| Replay {
                group: args.name.to_owned(),
                ..r.clone()
            })
            .collect(),
    };
    // Only the model's own files change; anything else in the folder comes along untouched, and
    // a first adoption never replaces a spec that is already there.
    let spec_name = format!("{module}.tla");
    ensure!(
        old.is_some() || !dir.join(&spec_name).exists(),
        "{} exists but is not part of a model: move it, or pick another name",
        dir.join(&spec_name).display()
    );
    let spec = spec.replacen(
        &format!("MODULE {}", group.module),
        &format!("MODULE {module}"),
        1,
    );
    // The whole folder is written as a new generation beside the old one, then swapped in, so a
    // reader or an interrupted adopt never sees a new spec with an old model.
    let next = fv_root.join(format!(".{}.next", args.name));
    fs::create_dir_all(&next)?;
    if dir.is_dir() {
        copy_tree(&dir, &next, &["model.json", spec_name.as_str()])?;
    }
    let staged_spec = stage(&next.join(&spec_name), spec.as_bytes())?;
    fs::rename(&staged_spec, next.join(&spec_name))?;
    let staged_model = stage(
        &next.join("model.json"),
        (serde_json::to_string_pretty(&model)? + "\n").as_bytes(),
    )?;
    fs::rename(&staged_model, next.join("model.json"))?;
    let prev = fv_root.join(format!(".{}.prev", args.name));
    if dir.exists() {
        fs::rename(&dir, &prev)?;
    }
    fs::rename(&next, &dir)?;
    if prev.exists() {
        fs::remove_dir_all(&prev)?;
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_interrupted_swap_is_undone() {
        let root = std::env::temp_dir().join(format!("overview-me-recover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // Stopped after moving the old folder aside, before the new one moved in.
        std::fs::create_dir_all(root.join(".m.prev")).expect("prev");
        std::fs::write(root.join(".m.prev/model.json"), "old").expect("old model");
        std::fs::create_dir_all(root.join(".m.next")).expect("next");
        super::recover(&root, "m").expect("recover");
        assert_eq!(
            std::fs::read_to_string(root.join("m/model.json")).expect("model"),
            "old"
        );
        assert!(!root.join(".m.prev").exists() && !root.join(".m.next").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names_are_kebab_case_and_modules_pascal_case() {
        assert!(super::valid_name("referral-settlement"));
        assert!(super::valid_name("job2"));
        for bad in ["", "Referral", "a--b", "-a", "a_b", "a b", "2fa"] {
            assert!(!super::valid_name(bad), "{bad}");
        }
        assert_eq!(
            super::module_name("referral-settlement"),
            "ReferralSettlement"
        );
    }
}
