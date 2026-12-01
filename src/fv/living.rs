//! Living models: a group's plan and filled spec kept in the repo under `fv/<name>/`, so its
//! promises are checked again on every later change, not only on the PR that found them.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Assumption, Config, ConfigKind, FvMap, Group, Plan, Replay, read_json, results, skeleton,
    write_json,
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
    /// The commit the fills were last checked at: a fill whose cited code changed since is stale.
    #[serde(rename = "verifiedAt")]
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    pub verified_at: String,
    pub plan: Plan,
    #[serde(default)]
    pub assumptions: Vec<Assumption>,
    /// Violated promises the team accepts, with why. A check does not fail on them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accepted: BTreeMap<String, String>,
    /// Promises no longer checked, with why. A promise leaves a model only this way.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub retired: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replays: Vec<Replay>,
}

/// A model name: lowercase words joined by dashes, such as `referral-settlement`.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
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

pub(super) struct Adopt<'a> {
    pub group: &'a str,
    pub name: &'a str,
    pub update: bool,
    pub accept: &'a [String],
    pub retire: &'a [String],
}

/// Writes `fv/<name>/` in the repo from a checked group. Refuses a model with a promise that
/// has no verdict, one whose guards-off runs show nothing, or a violation nobody accepted.
pub(super) fn adopt(
    git: &Git,
    root: &Path,
    groups: &[Group],
    configs: &[Config],
    map: &FvMap,
    args: &Adopt<'_>,
) -> Result<PathBuf> {
    ensure!(
        valid_name(args.name),
        "model name {:?}: use lowercase words joined by dashes, such as referral-settlement",
        args.name
    );
    let group = groups
        .iter()
        .find(|g| g.id == args.group)
        .with_context(|| format!("no modelled group {}", args.group))?;
    let plan = map
        .plans
        .iter()
        .find(|p| p.group == group.id)
        .with_context(|| format!("the map has no plan for {}", group.id))?;
    let spec = fs::read_to_string(root.join(group.spec()))?;
    let added = skeleton::added_promises(&skeleton::regions(&spec).1);
    let promises: Vec<String> = group
        .promises
        .iter()
        .chain(&added)
        .map(|p| p.name.clone())
        .collect();

    // Every promise needs a verdict, and the guards must matter.
    let (checker, verdicts, _) = results::load(git, root, configs)?;
    let own: Vec<&Config> = configs.iter().filter(|c| c.group == group.id).collect();
    let mut violated = Vec::new();
    for c in &own {
        let v = &verdicts[&c.key()];
        let ConfigKind::Main { promise } = &c.kind else {
            continue;
        };
        ensure!(
            v.valid_for(c),
            "{promise} in {} has no verdict: run fv check until every promise has one",
            group.id
        );
        if v.exit != 0 {
            violated.push(promise.clone());
        }
    }
    if own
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

    let dir = PathBuf::from(git.run(&["rev-parse", "--show-toplevel"])?.trim())
        .join("fv")
        .join(args.name);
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
            "{} does not exist: adopt it without --update first",
            dir.display()
        );
        None
    };

    let mut accepted = old.as_ref().map(|m| m.accepted.clone()).unwrap_or_default();
    accepted.extend(reasons("accept", args.accept)?);
    let mut retired = old.as_ref().map(|m| m.retired.clone()).unwrap_or_default();
    let retiring = reasons("retire", args.retire)?;
    // A promise leaves only by being retired, with a reason.
    if let Some(old) = &old {
        for gone in old.plan.promises.iter().filter(|p| !promises.contains(p)) {
            if !retiring.contains_key(gone) && !retired.contains_key(gone) {
                bail!("{gone} is no longer in the model: pass --retire {gone}=<why> to drop it");
            }
        }
    }
    for promise in retiring.keys() {
        ensure!(
            !promises.contains(promise),
            "--retire {promise}: it is still in the plan; remove it from the plan's promises first"
        );
    }
    retired.extend(retiring);
    accepted.retain(|p, _| promises.contains(p));
    let unaccepted: Vec<&String> = violated
        .iter()
        .filter(|p| !accepted.contains_key(*p))
        .collect();
    if !unaccepted.is_empty() {
        bail!(
            "violated, not accepted: {}. Fix the code, or pass --accept <promise>=<why> for each one the team accepts",
            unaccepted
                .iter()
                .map(|p| p.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    let mut plan = plan.clone();
    plan.group = args.name.to_owned();
    plan.promises = promises;
    let model = Model {
        name: args.name.to_owned(),
        generator: env!("CARGO_PKG_VERSION").to_owned(),
        checker: checker.trim().to_owned(),
        verified_at: map.head.clone(),
        plan,
        assumptions: map.assumptions.clone(),
        accepted,
        retired,
        replays: map
            .replays
            .iter()
            .filter(|r| r.group == group.id)
            .cloned()
            .collect(),
    };
    fs::create_dir_all(&dir)?;
    // The spec under the model's own module name; its stale specs go.
    let module = module_name(args.name);
    for entry in fs::read_dir(&dir)?.flatten() {
        if entry.path().extension().is_some_and(|e| e == "tla") {
            fs::remove_file(entry.path())?;
        }
    }
    let spec = spec.replacen(
        &format!("MODULE {}", group.module),
        &format!("MODULE {module}"),
        1,
    );
    fs::write(dir.join(format!("{module}.tla")), spec)?;
    write_json(&model_path, &model)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_are_kebab_case_and_modules_pascal_case() {
        assert!(super::valid_name("referral-settlement"));
        assert!(super::valid_name("job2"));
        for bad in ["", "Referral", "a--b", "-a", "a_b", "a b"] {
            assert!(!super::valid_name(bad), "{bad}");
        }
        assert_eq!(
            super::module_name("referral-settlement"),
            "ReferralSettlement"
        );
    }
}
