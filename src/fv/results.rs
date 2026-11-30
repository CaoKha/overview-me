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

use super::{Config, ConfigKind, read_json, write_json};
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
    /// A result that says something about the code. Anything else is a model error.
    pub fn valid_for(&self, config: &Config) -> bool {
        if self.output.distinct.is_none() || self.output.generated.is_none() {
            return false;
        }
        let promise = match &config.kind {
            ConfigKind::Main { promise } | ConfigKind::Mutation { promise } => promise,
        };
        let traced = self.output.trace.as_ref().is_some_and(|t| !t.is_empty());
        let violated = match (
            self.exit,
            self.output.status.as_str(),
            self.output.name.as_deref(),
        ) {
            (0, "ok", None) => None,
            (12, "invariant", Some(name)) | (13, "liveness", Some(name))
                if name != "TypeOK" && traced =>
            {
                Some(name)
            }
            // everystate names no property for a liveness violation; a config checks one.
            (13, "liveness", None) if traced => Some(promise.as_str()),
            _ => return false,
        };
        violated.is_none_or(|name| name == promise)
    }
}

/// Groups whose guards-off configs all passed: their model ignores the guards.
pub(super) fn guards_ignored<'a>(
    configs: &'a [Config],
    verdict: impl Fn(&Config) -> Option<&'a Verdict>,
) -> Vec<&'a str> {
    let mut groups: BTreeMap<&str, bool> = BTreeMap::new();
    for c in configs
        .iter()
        .filter(|c| matches!(c.kind, ConfigKind::Mutation { .. }))
    {
        let broke = verdict(c).is_some_and(|v| v.exit != 0);
        *groups.entry(&c.group).or_default() |= broke;
    }
    groups
        .into_iter()
        .filter(|(_, broke)| !broke)
        .map(|(g, _)| g)
        .collect()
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

fn key(git: &Git, root: &Path, config: &Config, version: &str) -> Result<String> {
    let spec = format!("{}/{}.tla", config.group, config.module);
    let mut inputs = fs::read(root.join(&spec)).with_context(|| format!("reading {spec}"))?;
    inputs.push(0);
    inputs.extend_from_slice(config.text.as_bytes());
    inputs.push(0);
    inputs.extend_from_slice(version.as_bytes());
    git.hash_object(&inputs)
}

/// A limit from the environment, else the default.
fn limit(var: &str, default: u64) -> u64 {
    std::env::var(var)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Resident memory of a process in MB: `/proc` on Linux, `ps` elsewhere.
fn rss_mb(pid: u32) -> Option<u64> {
    // Linux: read it without spawning a process on every poll.
    let kb = if let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) {
        status
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))?
            .trim()
            .trim_end_matches("kB")
            .trim()
            .parse::<u64>()
            .ok()?
    } else {
        let out = Command::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .ok()?
    };
    Some(kb / 1024)
}

/// Kills `child` once `parent` is gone. A checker that outlives `fv check` (killed by a timeout
/// or a signal, even `SIGKILL`) no longer has its memory polled, so it must not keep running.
fn watchdog(parent: u32, child: u32) -> Option<std::process::Child> {
    Command::new("sh")
        .args([
            "-c",
            r#"while kill -0 "$1" 2>/dev/null; do sleep 1; done; kill -9 "$2" 2>/dev/null"#,
            "watchdog",
            &parent.to_string(),
            &child.to_string(),
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()
}

/// Runs everystate, stopping it past `OVERVIEW_ME_FV_SECONDS` (default 120) or
/// `OVERVIEW_ME_FV_MEMORY_MB` (default 4096). A stopped run has no verdict.
pub(super) fn evaluate(dir: &Path, config: &Config) -> Result<(Verdict, f64)> {
    let start = Instant::now();
    let (max_seconds, max_mb) = (
        limit("OVERVIEW_ME_FV_SECONDS", 120),
        limit("OVERVIEW_ME_FV_MEMORY_MB", 4096),
    );
    let out_path = dir.join(format!("{}.out", config.file));
    let args = ["-json", "-workers", "auto", "-config", &config.file];
    let spec = format!("{}.tla", config.module);
    // Resident memory is polled: everystate reserves gigabytes of address space at start, so
    // a virtual-memory cap (`ulimit -v`) would stop it before it checks anything.
    let mut command = Command::new("everystate");
    command.current_dir(dir).args(args).arg(&spec);
    let spawned = command
        .stdout(fs::File::create(&out_path)?)
        .stderr(std::process::Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            let _ = fs::remove_file(&out_path);
            return Err(checker_error(e));
        }
    };
    let mut guard = watchdog(std::process::id(), child.id());
    let mut stopped = None;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let over = if start.elapsed().as_secs() >= max_seconds {
            Some(format!("stopped after {max_seconds} s"))
        } else {
            rss_mb(child.id())
                .filter(|&mb| mb > max_mb)
                .map(|mb| format!("stopped at {mb} MB (limit {max_mb} MB)"))
        };
        if let Some(reason) = over {
            let _ = child.kill();
            stopped = Some(format!(
                "{reason}: no verdict yet. Never drop the promise: after a time limit with a small state count, raise OVERVIEW_ME_FV_SECONDS; otherwise make the model smaller"
            ));
            break child.wait()?;
        }
        // Poll fast at first so small models report their real time, then every 100 ms.
        let waited = start.elapsed().as_millis() as u64;
        std::thread::sleep(std::time::Duration::from_millis(
            (waited / 10).clamp(2, 100),
        ));
    };
    if let Some(guard) = guard.as_mut() {
        let _ = guard.kill();
        let _ = guard.wait();
    }
    let stdout = fs::read_to_string(&out_path).unwrap_or_default();
    let _ = fs::remove_file(&out_path);
    let result = stdout
        .trim_end()
        .lines()
        .last()
        .and_then(|line| serde_json::from_str(line).ok())
        .filter(|_| stopped.is_none())
        .unwrap_or_else(|| CheckerOutput {
            status: if stopped.is_some() {
                "limit"
            } else {
                "checker-error"
            }
            .to_owned(),
            name: None,
            distinct: None,
            generated: None,
            trace: None,
            loop_to: None,
            message: Some(
                stopped.unwrap_or_else(|| "everystate did not print a JSON result".to_owned()),
            ),
        });
    Ok((
        Verdict {
            exit: status.code().unwrap_or(-1),
            output: result,
        },
        start.elapsed().as_secs_f64(),
    ))
}

pub(super) fn check(git: &Git, root: &Path, configs: &[Config]) -> Result<bool> {
    let version = version()?;
    let file = root.join("results.json");
    let timing_file = root.join("timings.json");
    // Only valid verdicts with recorded timings are reusable; failed runs are retried.
    let old: Results = read_json(&file).unwrap_or_default();
    let old_timings: Timings = read_json(&timing_file).unwrap_or_default();
    let mut cached: BTreeMap<_, _> = configs
        .iter()
        .filter_map(|config| {
            let path = config.key();
            let entry = old.get(&path)?;
            let seconds = *old_timings.get(&path)?;
            entry
                .verdict
                .valid_for(config)
                .then(|| (entry.key.clone(), (entry.verdict.clone(), seconds)))
        })
        .collect();
    for config in configs {
        fs::write(root.join(config.key()), &config.text)?;
    }
    let mut results = Results::new();
    let mut timings = Timings::new();
    let mut ok = true;
    for config in configs {
        let path = config.key();
        let key = key(git, root, config, &version)?;
        let (verdict, seconds) =
            if let Some(result) = cached.get(&key).filter(|(v, _)| v.valid_for(config)) {
                println!("Reused {path}");
                result.clone()
            } else {
                evaluate(&root.join(&config.group), config)?
            };
        let valid = verdict.valid_for(config);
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
            match (valid, verdict.output.status.as_str()) {
                (true, _) => "",
                (false, "limit") => " — no verdict",
                (false, _) => " — model error",
            },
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
    for group in guards_ignored(configs, |c| results.get(&c.key()).map(|e| &e.verdict)) {
        println!(
            "{group}: model error: switching every guard off breaks no promise; the effects must depend on the guards"
        );
        ok = false;
    }
    Ok(ok)
}

pub(super) fn load(
    git: &Git,
    root: &Path,
    configs: &[Config],
) -> Result<(String, Verdicts, Timings)> {
    let results: Results =
        read_json(&root.join("results.json")).context("run fv check before rendering")?;
    let timings = match fs::read(root.join("timings.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("reading timings.json")?,
        Err(e) if e.kind() == ErrorKind::NotFound => Timings::new(),
        Err(e) => return Err(e).context("reading timings.json"),
    };
    let version = version()?;
    let mut by_config = BTreeMap::new();
    for config in configs {
        let path = config.key();
        let key = key(git, root, config, &version)?;
        let entry = results
            .get(&path)
            .filter(|entry| entry.key == key)
            .with_context(|| format!("{path} has no current result; run fv check"))?;
        by_config.insert(path, entry.verdict.clone());
    }
    Ok((version, by_config, timings))
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn watchdog_kills_the_checker_when_fv_check_dies() {
        let sleep = || Command::new("sleep").arg("60").spawn().expect("sleep");
        let (mut parent, mut child) = (sleep(), sleep());
        let mut guard = super::watchdog(parent.id(), child.id()).expect("watchdog");
        parent.kill().expect("kill");
        parent.wait().expect("wait");
        let start = Instant::now();
        while child.try_wait().expect("try_wait").is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "checker still running"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        guard.wait().expect("watchdog exits");
    }
}
