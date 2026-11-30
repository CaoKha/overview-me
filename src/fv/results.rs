//! Run everystate and store its last-line JSON, keyed by the exact checker inputs.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Config, FvMap, Kind, configs, read_json, write_json};
use crate::git::Git;

const INSTALL: &str =
    "everystate not found: install it with npm install -g everystate or cargo install everystate";

#[derive(Serialize, Deserialize)]
pub(super) struct Results {
    pub version: String,
    // Identical inputs in different groups can share a hash. Keep an entry for every config.
    entries: BTreeMap<String, BTreeMap<String, Verdict>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Verdict {
    pub exit: i32,
    #[serde(flatten)]
    pub output: CheckerOutput,
    pub seconds: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CheckerOutput {
    pub status: String,
    pub name: Option<String>,
    pub distinct: Option<u64>,
    pub generated: Option<u64>,
    pub trace: Option<Vec<TraceStep>>,
    #[serde(rename = "loopTo", skip_serializing_if = "Option::is_none")]
    pub loop_to: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct TraceStep {
    pub action: Option<String>,
    state: Value,
}

impl Verdict {
    pub fn valid_for(&self, map: &FvMap, config: &Config) -> bool {
        if self.output.distinct.is_none() || self.output.generated.is_none() {
            return false;
        }
        match (
            self.exit,
            self.output.status.as_str(),
            self.output.name.as_deref(),
        ) {
            (0, "ok", None) => config.kind == Kind::Main,
            (12, "invariant", Some(name)) | (13, "liveness", Some(name)) => {
                if name == "TypeOK" || self.output.trace.as_ref().is_none_or(Vec::is_empty) {
                    return false;
                }
                if config.kind == Kind::Mutation {
                    config.expect == Some(self.exit) && config.breaks.as_deref() == Some(name)
                } else {
                    map.promises.iter().any(|p| {
                        p.name == name && p.module == config.module() && p.group == config.group
                    })
                }
            }
            _ => false,
        }
    }
}

fn invoke(mut command: Command) -> Result<Output> {
    match command.output() {
        Err(e) if e.kind() == ErrorKind::NotFound => bail!("{INSTALL}"),
        out => out.context("running everystate"),
    }
}

fn version() -> Result<Option<String>> {
    let output = match Command::new("everystate").arg("--version").output() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        out => out.context("running everystate --version")?,
    };
    ensure!(
        output.status.success(),
        "everystate --version failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(Some(String::from_utf8(output.stdout)?))
}

fn key(git: &Git, root: &Path, config: &Config, version: &str) -> Result<String> {
    let dir = root.join(&config.group);
    let mut bytes = fs::read(dir.join(format!("{}.tla", config.module())))?;
    bytes.push(0);
    bytes.extend(fs::read(dir.join(&config.file))?);
    bytes.push(0);
    bytes.extend_from_slice(version.as_bytes());
    git.hash_object(&bytes)
}

pub(super) fn evaluate(dir: &Path, config: &Config) -> Result<Verdict> {
    let start = Instant::now();
    let mut command = Command::new("everystate");
    command.current_dir(dir).args([
        "-json",
        "-workers",
        "auto",
        "-config",
        &config.file,
        &format!("{}.tla", config.module()),
    ]);
    let output = invoke(command)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let result = stdout
        .trim_end()
        .lines()
        .last()
        .and_then(|line| serde_json::from_str(line).ok())
        .unwrap_or_else(|| CheckerOutput {
            status: "checker-error".to_owned(),
            name: None,
            distinct: None,
            generated: None,
            trace: None,
            loop_to: None,
            message: Some("everystate did not print a JSON result".to_owned()),
        });
    Ok(Verdict {
        exit: output.status.code().unwrap_or(-1),
        output: result,
        seconds: start.elapsed().as_secs_f64(),
    })
}

pub(super) fn check(git: &Git, root: &Path, map: &FvMap) -> Result<bool> {
    let Some(version) = version()? else {
        eprintln!("{INSTALL}");
        return Ok(false);
    };
    let file = root.join("results.json");
    let old: Option<Results> = if file.exists() {
        Some(read_json(&file)?)
    } else {
        None
    };
    let mut results = Results {
        version,
        entries: BTreeMap::new(),
    };
    let mut ok = true;
    for config in configs(map) {
        let path = config.key();
        let key = key(git, root, &config, &results.version)?;
        let cached = results
            .entries
            .get(&key)
            .or_else(|| old.as_ref()?.entries.get(&key))
            .and_then(|group| group.values().next());
        let verdict = if let Some(verdict) = cached {
            println!("Reused {path}");
            verdict.clone()
        } else {
            evaluate(&root.join(&config.group), &config)?
        };
        let valid = verdict.valid_for(map, &config);
        ok &= valid;
        println!(
            "{path}: exit {} ({}){}{}",
            verdict.exit,
            verdict.output.status,
            verdict
                .output
                .name
                .as_ref()
                .map_or_else(String::new, |n| format!(" {n}")),
            if valid { "" } else { " — model error" },
        );
        if !valid && let Some(message) = &verdict.output.message {
            eprintln!("{message}");
        }
        results
            .entries
            .entry(key)
            .or_default()
            .insert(path, verdict);
    }
    write_json(&file, &results)?;
    println!("Wrote {}", file.display());
    Ok(ok)
}

impl Results {
    pub fn load(
        git: &Git,
        root: &Path,
        map: &FvMap,
    ) -> Result<(String, BTreeMap<String, Verdict>)> {
        let results: Self =
            read_json(&root.join("results.json")).context("run fv check before rendering")?;
        let mut by_config = BTreeMap::new();
        for config in configs(map) {
            let path = config.key();
            let key = key(git, root, &config, &results.version)?;
            let verdict = results
                .entries
                .get(&key)
                .and_then(|bucket| bucket.get(&path))
                .with_context(|| format!("{path} has no current result; run fv check"))?;
            by_config.insert(path, verdict.clone());
        }
        Ok((results.version, by_config))
    }
}

/// Added promises use the same TLC config keys as the catalogue. Ignore config comments.
pub(super) fn declares(config: &str, name: &str) -> bool {
    let mut checking = false;
    config
        .lines()
        .flat_map(|line| {
            line.split("\\*")
                .next()
                .unwrap_or_default()
                .split_whitespace()
        })
        .any(|word| {
            match word {
                "INVARIANT" | "INVARIANTS" | "PROPERTY" | "PROPERTIES" => checking = true,
                "SPECIFICATION" | "INIT" | "NEXT" | "CONSTANT" | "CONSTANTS" | "CHECK_DEADLOCK"
                | "CONSTRAINT" | "CONSTRAINTS" | "ACTION_CONSTRAINT" | "ACTION_CONSTRAINTS"
                | "SYMMETRY" | "VIEW" | "ALIAS" | "POSTCONDITION" => checking = false,
                _ => return checking && word == name,
            }
            false
        })
}
