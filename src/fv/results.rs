//! Run everystate and store its last-line JSON, keyed by the exact checker inputs.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Catalogue, Config, FvMap, Model, generated, read_json, write_json};
use crate::git::Git;

const INSTALL: &str =
    "everystate not found: install it with npm install -g everystate or cargo install everystate";

type Results = BTreeMap<String, Entry>;
type Timings = BTreeMap<String, f64>;
type Verdicts = BTreeMap<String, Verdict>;

#[derive(Serialize, Deserialize)]
struct Entry {
    key: String,
    verdict: Verdict,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Verdict {
    pub exit: i32,
    #[serde(flatten)]
    pub output: CheckerOutput,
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
    pub state: Value,
}

impl Verdict {
    pub fn valid_for(&self, catalogue: &Catalogue, map: &FvMap, config: &Config) -> bool {
        if self.output.distinct.is_none() || self.output.generated.is_none() {
            return false;
        }
        match (
            self.exit,
            self.output.status.as_str(),
            self.output.name.as_deref(),
        ) {
            (0, "ok", None) => config.mutation.is_none(),
            (12, "invariant", Some(name)) | (13, "liveness", Some(name)) => {
                if name == "TypeOK" || self.output.trace.as_ref().is_none_or(Vec::is_empty) {
                    return false;
                }
                if let Some(promise) = config.promise() {
                    return promise == name
                        && catalogue
                            .module(config.module())
                            .is_ok_and(|module| self.exit == module.expected_exit(promise));
                }
                map.added.iter().any(|p| {
                    p.name == name && p.module == config.module() && p.group == config.group
                })
            }
            _ => false,
        }
    }
}

fn checker_error(e: std::io::Error) -> anyhow::Error {
    if e.kind() == ErrorKind::NotFound {
        anyhow::anyhow!(INSTALL)
    } else {
        anyhow::Error::from(e).context("running everystate")
    }
}

pub(super) fn version() -> Result<String> {
    let output = Command::new("everystate")
        .arg("--version")
        .output()
        .map_err(checker_error)?;
    ensure!(
        output.status.success(),
        "everystate --version failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn key(
    git: &Git,
    root: &Path,
    config: &Config,
    version: &str,
    files: &BTreeMap<String, String>,
) -> Result<String> {
    let bytes = |path: &str| {
        if let Some(content) = files.get(path) {
            Ok(content.as_bytes().to_vec())
        } else {
            fs::read(root.join(path)).with_context(|| format!("reading {path}"))
        }
    };
    let mut inputs = Vec::new();
    if config.module().starts_with("Added") {
        let mut specs = fs::read_dir(root.join(&config.group))?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        specs.sort_unstable();
        for spec in specs
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "tla") && p.is_file())
        {
            let name = spec.file_name().context("spec has no filename")?;
            let content = fs::read(spec).with_context(|| format!("reading {}", spec.display()))?;
            inputs.extend_from_slice(name.as_encoded_bytes());
            inputs.push(0);
            inputs.extend_from_slice(&(content.len() as u64).to_le_bytes());
            inputs.extend(content);
        }
    } else {
        inputs = bytes(&format!("{}/{}.tla", config.group, config.module()))?;
    }
    inputs.push(0);
    inputs.extend(bytes(&config.key())?);
    inputs.push(0);
    inputs.extend_from_slice(version.as_bytes());
    git.hash_object(&inputs)
}

pub(super) fn evaluate(dir: &Path, config: &Config) -> Result<(Verdict, f64)> {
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
    let output = command.output().map_err(checker_error)?;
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
    Ok((
        Verdict {
            exit: output.status.code().unwrap_or(-1),
            output: result,
        },
        start.elapsed().as_secs_f64(),
    ))
}

pub(super) fn check(
    git: &Git,
    root: &Path,
    catalogue: &Catalogue,
    model: &Model,
    map: &FvMap,
) -> Result<bool> {
    let version = version()?;
    let file = root.join("results.json");
    let timing_file = root.join("timings.json");
    // Only completed verdicts with recorded timings are reusable.
    let old: Results = read_json(&file).unwrap_or_default();
    let old_timings: Timings = read_json(&timing_file).unwrap_or_default();
    let mut cached: BTreeMap<_, _> = model
        .configs
        .iter()
        .filter_map(|config| {
            let path = config.key();
            let entry = old.get(&path)?;
            let seconds = *old_timings.get(&path)?;
            entry
                .verdict
                .valid_for(catalogue, map, config)
                .then(|| (entry.key.clone(), (entry.verdict.clone(), seconds)))
        })
        .collect();
    let files = generated(catalogue, model, map)?;
    for (path, content) in &files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().context("generated file has no parent")?)?;
        fs::write(path, content)?;
    }
    let mut results = Results::new();
    let mut timings = Timings::new();
    let mut ok = true;
    for config in &model.configs {
        let path = config.key();
        let key = key(git, root, config, &version, &files)?;
        let (verdict, seconds) = if let Some(result) = cached
            .get(&key)
            .filter(|(verdict, _)| verdict.valid_for(catalogue, map, config))
        {
            println!("Reused {path}");
            result.clone()
        } else {
            evaluate(&root.join(&config.group), config)?
        };
        let valid = verdict.valid_for(catalogue, map, config);
        if valid {
            cached.insert(key.clone(), (verdict.clone(), seconds));
        }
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
        timings.insert(path.clone(), seconds);
        results.insert(path, Entry { key, verdict });
    }
    write_json(&timing_file, &timings)?;
    write_json(&file, &results)?;
    println!("Wrote {}", file.display());
    Ok(ok)
}

pub(super) fn load(
    git: &Git,
    root: &Path,
    catalogue: &Catalogue,
    model: &Model,
    map: &FvMap,
) -> Result<(String, Verdicts, Timings)> {
    let results: Results =
        read_json(&root.join("results.json")).context("run fv check before rendering")?;
    let timings = match fs::read(root.join("timings.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("reading timings.json")?,
        Err(e) if e.kind() == ErrorKind::NotFound => Timings::new(),
        Err(e) => return Err(e).context("reading timings.json"),
    };
    let version = version()?;
    let files = generated(catalogue, model, map)?;
    let mut by_config = BTreeMap::new();
    for config in &model.configs {
        let path = config.key();
        let key = key(git, root, config, &version, &files)?;
        let entry = results
            .get(&path)
            .filter(|entry| entry.key == key)
            .with_context(|| format!("{path} has no current result; run fv check"))?;
        by_config.insert(path, entry.verdict.clone());
    }
    Ok((version, by_config, timings))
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
