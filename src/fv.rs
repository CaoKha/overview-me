//! Model-check the concurrency design of a PR with TLA+. The CLI writes a skeleton spec from the
//! code (processes, one action per SQL statement, transactions, locks, guards, mutations); the
//! model fills only the marked regions (state, effects, promise formulas).

mod detect;
mod report;
mod results;
mod skeleton;
mod statement;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::findings::Severity;
use crate::git::Git;
use crate::rules::Rules;

#[derive(Subcommand)]
pub enum Command {
    /// Scan committed code, write the facts and a TLA+ skeleton per group with regions to fill.
    Extract {
        #[arg(long)]
        base: String,
        #[arg(long)]
        head: String,
        /// Previous head: carry its fills and mark those whose cited lines changed.
        #[arg(long, conflicts_with = "fresh")]
        from: Option<String>,
        /// Replace existing specs and the map, discarding fills.
        #[arg(long)]
        fresh: bool,
        /// Also model this ranked group (repeatable). The top two are always modelled.
        #[arg(long = "group")]
        groups: Vec<String>,
    },
    /// Check that the specs keep their skeleton, every region is filled and citations hold.
    Validate { map: PathBuf },
    /// Check every configuration with everystate, reusing unchanged results.
    Check { map: PathBuf },
    /// Write the standalone report with prose slots.
    Render {
        map: PathBuf,
        /// Replace the report, discarding filled slots.
        #[arg(long)]
        fresh: bool,
    },
}

/// A promise kind the facts can call for (`fv-promises.json`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kind {
    name: String,
    /// The fact combination that calls for it: `status-credit`, `read-update` or `cutoff`.
    when: String,
    severity: Severity,
    text: String,
    hint: String,
}

const FACTS: &[&str] = &["status-credit", "read-update", "cutoff"];

fn kinds() -> Result<Vec<Kind>> {
    let kinds: Vec<Kind> = serde_json::from_str(include_str!("../fv-promises.json"))
        .context("parsing fv-promises.json")?;
    for k in &kinds {
        ensure!(
            FACTS.contains(&k.when.as_str()),
            "fv-promises.json: unknown `when` {}",
            k.when
        );
    }
    Ok(kinds)
}

/// What the model writes besides the specs: cited assumptions.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "FV map")]
struct FvMap {
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    base: String,
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    head: String,
    #[serde(default)]
    assumptions: Vec<Assumption>,
    /// Ranked groups modelled besides the top two, added with `fv extract --group`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    also: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Assumption {
    text: String,
    cite: Cite,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stale: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Cite {
    path: String,
    line: usize,
    symbol: String,
}

/// One group: the code facts, and the skeleton generated from them.
#[derive(Serialize)]
struct Group {
    id: String,
    module: String,
    files: Vec<String>,
    facts: Vec<&'static str>,
    statements: Vec<statement::Statement>,
    timestamps: Vec<statement::Timestamp>,
    processes: Vec<statement::Process>,
    #[serde(rename = "notModelled")]
    omitted: Vec<statement::Process>,
    actions: Vec<skeleton::Action>,
    guards: Vec<skeleton::Guard>,
    promises: Vec<skeleton::Promise>,
    #[serde(skip)]
    skeleton: String,
    /// Critical promises, all promises, changed statements: the order groups are modelled in.
    #[serde(skip)]
    rank: (usize, usize, usize),
}

impl Group {
    fn spec(&self) -> String {
        format!("{}/{}.tla", self.id, self.module)
    }
}

#[derive(Serialize)]
struct Facts<'a> {
    base: &'a str,
    head: &'a str,
    groups: &'a [Group],
}

/// Facts and skeletons for `base...head`: the same commits always give the same bytes.
///
/// A group starts from a process that runs a statement the PR changed (a seed), adds up to two
/// partners that share a written or locked table with it, and keeps only the steps on those tables.
fn build(git: &Git, rules: &Rules, base: &str, head: &str) -> Result<Vec<Group>> {
    let patterns = detect::Patterns::load()?;
    let kinds = kinds()?;
    let scan = detect::scan(git, rules, base, head, &patterns)?;
    // Seed data, scripts and fixtures do not run next to production code.
    let files: Vec<(&str, &detect::File)> = scan
        .files
        .iter()
        .filter(|(p, _)| patterns.matches("skip-path", p).next().is_none())
        .map(|(p, f)| (p.as_str(), f))
        .collect();
    let statements: Vec<_> = files
        .iter()
        .flat_map(|(_, f)| f.syntax.statements.iter().cloned())
        .collect();
    let transactions: Vec<_> = files
        .iter()
        .flat_map(|(_, f)| f.syntax.transactions.iter().cloned())
        .collect();
    let tables: BTreeSet<String> = statements
        .iter()
        .flat_map(|s| s.all())
        .map(|s| s.table.clone())
        .collect();
    let processes = statement::processes(git, head, &files, &statements, &tables)?;
    let changed = |s: &statement::Statement| {
        s.all().any(|x| {
            scan.changed.get(&x.source.cite.path).is_some_and(|r| {
                r.iter()
                    .any(|&(a, b)| x.source.cite.line <= b && a <= x.source.end)
            })
        })
    };
    let run = |p: &statement::Process| -> Vec<&statement::Statement> {
        p.steps
            .iter()
            .flat_map(|s| statements[s.statement].all())
            .collect()
    };
    // Tables a process writes or locks, and every table it touches.
    let strong: Vec<BTreeSet<&str>> = processes
        .iter()
        .map(|p| {
            run(p)
                .into_iter()
                .filter(|s| s.kind == "write" || s.lock.is_some())
                .map(|s| s.table.as_str())
                .collect()
        })
        .collect();
    let touched: Vec<BTreeSet<&str>> = processes
        .iter()
        .map(|p| run(p).into_iter().map(|s| s.table.as_str()).collect())
        .collect();
    let changes: Vec<usize> = processes
        .iter()
        .map(|p| {
            p.steps
                .iter()
                .filter(|s| changed(&statements[s.statement]))
                .count()
        })
        .collect();
    let mut seeds: Vec<usize> = (0..processes.len())
        .filter(|&i| changes[i] > 0 && !strong[i].is_empty())
        .collect();
    seeds.sort_by_key(|&i| {
        (
            std::cmp::Reverse(changes[i]),
            processes[i].source.cite.clone(),
        )
    });

    let mut groups = Vec::new();
    let mut covered = BTreeSet::new();
    let mut signatures = BTreeSet::new();
    for seed in seeds {
        if !covered.insert(seed) {
            continue;
        }
        // A partner writes or locks a table the seed uses: a process that only reads cannot
        // break a promise about committed state.
        let overlap = |i: usize| strong[i].intersection(&touched[seed]).count();
        let mut partners: Vec<usize> = (0..processes.len())
            .filter(|&i| i != seed && overlap(i) > 0)
            .collect();
        partners.sort_by_key(|&i| {
            (
                std::cmp::Reverse(changes[i]),
                std::cmp::Reverse(overlap(i)),
                processes[i].source.cite.clone(),
            )
        });
        let omitted: Vec<_> = partners
            .iter()
            .skip(2)
            .map(|&i| processes[i].clone())
            .collect();
        let members: Vec<usize> = std::iter::once(seed)
            .chain(partners.into_iter().take(2))
            .collect();
        covered.extend(members.iter().copied().filter(|&i| changes[i] > 0));
        // Contended tables: the seed's writes (its two copies race on them), and tables one
        // member writes or locks that another member uses.
        let mut shared: BTreeSet<&str> = strong[seed].clone();
        for &i in &members {
            shared.extend(
                strong[i]
                    .iter()
                    .copied()
                    .filter(|t| members.iter().any(|&j| j != i && touched[j].contains(t))),
            );
        }
        // Two copies of the seed race with each other; one copy of each partner keeps the search small.
        let mut members: Vec<statement::Process> = members
            .iter()
            .map(|&i| {
                let mut p = processes[i].clone();
                p.copies = if i == seed { 2 } else { 1 };
                p.steps.retain(|s| {
                    statements[s.statement]
                        .all()
                        .any(|x| shared.contains(x.table.as_str()))
                });
                p
            })
            .collect();
        members.sort_by(|a, b| a.source.cite.cmp(&b.source.cite));
        let mut paths: BTreeSet<String> =
            members.iter().map(|p| p.source.cite.path.clone()).collect();
        paths.extend(
            members
                .iter()
                .flat_map(|p| &p.steps)
                .flat_map(|s| statements[s.statement].all())
                .map(|s| s.source.cite.path.clone()),
        );
        let timestamps: Vec<_> = files
            .iter()
            .flat_map(|(_, f)| &f.syntax.timestamps)
            .filter(|t| shared.contains(t.table.as_str()))
            .cloned()
            .collect();
        let facts = facts_of(&statements, &members, &timestamps);
        let has_timeout = members.iter().flat_map(|p| &p.steps).any(|s| {
            s.transaction.as_deref().is_some_and(|t| {
                transactions
                    .iter()
                    .any(|x| x.id == t && !x.timeouts.is_empty())
            })
        });
        // Two seeds that reach the same changed code on the same tables make the same model.
        let signature: BTreeSet<(&str, usize)> = members
            .iter()
            .flat_map(|p| &p.steps)
            .map(|s| &statements[s.statement])
            .filter(|s| changed(s))
            .map(|s| (s.source.cite.path.as_str(), s.source.cite.line))
            .collect();
        if (facts.is_empty() && !has_timeout)
            || signature.is_empty()
            || signatures.contains(&signature)
        {
            continue;
        }
        let critical = kinds
            .iter()
            .filter(|k| facts.contains(&k.when.as_str()) && k.severity == Severity::Critical)
            .count();
        let rank = (
            critical,
            kinds
                .iter()
                .filter(|k| facts.contains(&k.when.as_str()))
                .count()
                + usize::from(has_timeout),
            signature.len(),
        );
        signatures.insert(signature);
        groups.push(Group {
            id: String::new(),
            module: String::new(),
            files: paths.into_iter().collect(),
            facts,
            statements: members
                .iter()
                .flat_map(|p| &p.steps)
                .map(|s| statements[s.statement].clone())
                .collect(),
            timestamps,
            processes: members,
            omitted,
            actions: Vec::new(),
            guards: Vec::new(),
            promises: Vec::new(),
            skeleton: String::new(),
            rank,
        });
    }
    // Most critical promises first, then the most changed statements; ties by first process.
    groups.sort_by(|a, b| {
        b.rank
            .cmp(&a.rank)
            .then_with(|| a.processes[0].source.cite.cmp(&b.processes[0].source.cite))
    });
    for (i, group) in groups.iter_mut().enumerate() {
        group.id = format!("g{}", i + 1);
        group.module = format!("G{}", i + 1);
        let generated = skeleton::generate(&skeleton::Input {
            module: &group.module,
            head,
            statements: &statements,
            transactions: &transactions,
            processes: &group.processes,
            timestamps: !group.timestamps.is_empty(),
            kinds: &kinds,
            facts: &group.facts,
        });
        group.actions = generated.actions;
        group.guards = generated.guards;
        group.promises = generated.promises;
        group.skeleton = generated.text;
    }
    Ok(groups)
}

/// Which promise kinds the code calls for, from the statements each process runs.
fn facts_of(
    statements: &[statement::Statement],
    processes: &[statement::Process],
    timestamps: &[statement::Timestamp],
) -> Vec<&'static str> {
    let mut facts = BTreeSet::new();
    let flipped: BTreeSet<&str> = statements
        .iter()
        .flat_map(|s| s.all())
        .filter(|s| s.status_flip)
        .map(|s| s.table.as_str())
        .collect();
    for process in processes {
        let run: Vec<&statement::Statement> = process
            .steps
            .iter()
            .flat_map(|step| statements[step.statement].all())
            .collect();
        if run.iter().any(|s| s.status_flip) && run.iter().any(|s| s.balance_add) {
            facts.insert("status-credit");
        }
        for (i, write) in run.iter().enumerate() {
            if write.operation == "update"
                && !write.balance_add
                && !write.status_flip
                && run[..i]
                    .iter()
                    .any(|r| r.kind == "read" && r.table == write.table)
            {
                facts.insert("read-update");
            }
        }
        if run.iter().any(|s| {
            s.cutoff.iter().any(|(table, column)| {
                flipped.contains(table.as_str())
                    && timestamps
                        .iter()
                        .any(|t| &t.table == table && &t.column == column)
            })
        }) {
            facts.insert("cutoff");
        }
    }
    FACTS
        .iter()
        .copied()
        .filter(|f| facts.contains(f))
        .collect()
}

/// How many ranked groups are modelled without `--group`.
const TOP: usize = 2;

/// The groups to model: the top ones and those the map adds.
fn modelled(groups: Vec<Group>, also: &[String]) -> Vec<Group> {
    groups
        .into_iter()
        .enumerate()
        .filter(|(i, g)| *i < TOP || also.contains(&g.id))
        .map(|(_, g)| g)
        .collect()
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let data = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&data).with_context(|| format!("parsing {}", path.display()))
}

fn write_json(path: &Path, data: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(&serde_json::to_value(data)?)?;
    bytes.push(b'\n');
    fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\"'\"'"))
}

fn fv_dir(git: &Git, head: &str) -> Result<PathBuf> {
    Ok(git.store()?.join(format!("{head}.fv")))
}

pub fn run(git: &Git, rules: &Rules, command: Command) -> Result<bool> {
    let path = match &command {
        Command::Extract {
            base,
            head,
            from,
            fresh,
            groups,
        } => {
            extract(git, rules, base, head, from.as_deref(), *fresh, groups)?;
            return Ok(true);
        }
        Command::Validate { map } | Command::Check { map } | Command::Render { map, .. } => map,
    };
    let map: FvMap = read_json(path)?;
    let root = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(
        crate::validate::is_sha(&map.base)
            && crate::validate::is_sha(&map.head)
            && git.rev(&map.base)? == map.base
            && git.rev(&map.head)? == map.head,
        "FV map needs full base and head commit IDs"
    );
    let groups = modelled(build(git, rules, &map.base, &map.head)?, &map.also);
    let problems = validate(git, root, &groups, &map)?;
    if !problems.is_empty() {
        for problem in problems {
            eprintln!("{problem}");
        }
        return Ok(false);
    }
    match command {
        Command::Validate { .. } => println!("ok"),
        Command::Check { .. } => return results::check(git, root, &configs(root, &groups)?),
        Command::Render { fresh, .. } => {
            report::render(git, root, &groups, &configs(root, &groups)?, &map, fresh)?;
        }
        Command::Extract { .. } => unreachable!(),
    }
    Ok(true)
}

fn extract(
    git: &Git,
    rules: &Rules,
    base: &str,
    head: &str,
    from: Option<&str>,
    fresh: bool,
    add: &[String],
) -> Result<()> {
    let version = results::version()?;
    let base = git.rev(base)?;
    let head = git.rev(head)?;
    let candidates = build(git, rules, &base, &head)?;
    let dir = fv_dir(git, &head)?;
    fs::create_dir_all(&dir)?;
    write_json(
        &dir.join("facts.json"),
        &Facts {
            base: &base,
            head: &head,
            groups: &candidates,
        },
    )?;
    for id in add {
        ensure!(
            candidates.iter().any(|g| &g.id == id),
            "no group {id}; extract lists g1 to g{}",
            candidates.len()
        );
    }
    let map_path = dir.join("fv-map.json");
    let mut map = match read_json::<FvMap>(&map_path) {
        Ok(map) if !fresh => map,
        _ => FvMap {
            base: base.clone(),
            head: head.clone(),
            assumptions: Vec::new(),
            also: Vec::new(),
        },
    };
    map.also.extend(add.iter().cloned());
    map.also.sort_unstable();
    map.also.dedup();
    let rest: Vec<(String, usize, String)> = candidates
        .iter()
        .enumerate()
        .filter(|(i, g)| *i >= TOP && !map.also.contains(&g.id))
        .map(|(_, g)| {
            (
                g.id.clone(),
                g.promises.len(),
                g.processes
                    .iter()
                    .map(|p| p.source.cite.symbol.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        })
        .collect();
    let groups = modelled(candidates, &map.also);

    // Fills carried from a previous head: by group file overlap, then by region id.
    let previous = from
        .map(|prev| -> Result<_> {
            let prev = git.rev(prev)?;
            let changes = crate::facts::changed_head_lines(git, &prev, &head)?;
            let facts: serde_json::Value = read_json(&fv_dir(git, &prev)?.join("facts.json"))?;
            Ok((prev, changes, facts))
        })
        .transpose()?;
    let mut stale_total = 0;
    for group in &groups {
        let path = dir.join(group.spec());
        fs::create_dir_all(path.parent().context("spec has no folder")?)?;
        let text = if let Some((prev, changes, facts)) = &previous {
            let mut fills = carried(git, prev, facts, group)?;
            for action in &group.actions {
                let changed =
                    (action.cite.line..=action.end).any(|l| changes.changed(&action.cite.path, l));
                if let Some(body) = fills.get_mut(&action.name)
                    && changed
                    && skeleton::filled(body)
                {
                    body.insert_str(
                        0,
                        &format!(
                            "  {} {}:{} changed since {prev}\n",
                            skeleton::STALE,
                            action.cite.path,
                            action.cite.line
                        ),
                    );
                    stale_total += 1;
                }
            }
            skeleton::fill(&group.skeleton, &fills)
        } else if !fresh && path.exists() {
            fs::read_to_string(&path)?
        } else {
            group.skeleton.clone()
        };
        fs::write(&path, text)?;
    }
    if let Some((prev, changes, _)) = &previous
        && map.assumptions.is_empty()
        && let Ok(old) = read_json::<FvMap>(&fv_dir(git, prev)?.join("fv-map.json"))
    {
        for mut a in old.assumptions {
            a.stale = changes.carry(&mut a.cite.path, &mut a.cite.line);
            map.assumptions.push(a);
        }
    }
    write_json(&map_path, &map)?;

    println!("everystate {}", version.trim());
    println!("Wrote {}", dir.join("facts.json").display());
    for group in &groups {
        println!("{}: {}", group.id, group.files.join(", "));
        for p in &group.processes {
            println!(
                "  process {} {}:{} ({} copies, {} retries, {} statements)",
                p.source.cite.symbol,
                p.source.cite.path,
                p.source.cite.line,
                p.copies,
                p.retries,
                p.steps.len()
            );
        }
        for p in &group.omitted {
            println!(
                "  not modelled {} {}:{}",
                p.source.cite.symbol, p.source.cite.path, p.source.cite.line
            );
        }
        for g in &group.guards {
            println!(
                "  guard {} ({}) {}:{}",
                g.name, g.kind, g.cite.path, g.cite.line
            );
        }
        for p in &group.promises {
            println!(
                "  promise {} ({})",
                p.name,
                p.severity.label().to_lowercase()
            );
        }
        println!("  spec {}", dir.join(group.spec()).display());
    }
    for (id, promises, roots) in &rest {
        println!("not modelled: {id} ({promises} promises; {roots}); add it with --group {id}");
    }
    if stale_total > 0 {
        println!(
            "{stale_total} carried fills cite changed lines: review them and delete their `stale:` line"
        );
    }
    let map = shell_quote(&map_path);
    println!("Fill the regions of each spec, then run:");
    println!("  overview-me fv validate {map}");
    println!("  overview-me fv check {map}");
    println!("  overview-me fv render {map}");
    Ok(())
}

/// Fills of the previous head's group that shares the most files with `group`.
fn carried(
    git: &Git,
    prev: &str,
    facts: &serde_json::Value,
    group: &Group,
) -> Result<BTreeMap<String, String>> {
    let best = facts["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .max_by_key(|g| {
            let files: BTreeSet<&str> = g["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| f.as_str())
                .collect();
            (
                group
                    .files
                    .iter()
                    .filter(|f| files.contains(f.as_str()))
                    .count(),
                std::cmp::Reverse(g["id"].as_str().unwrap_or_default().to_owned()),
            )
        });
    let Some(best) = best else {
        return Ok(BTreeMap::new());
    };
    let spec = format!(
        "{}/{}.tla",
        best["id"].as_str().unwrap_or_default(),
        best["module"].as_str().unwrap_or_default()
    );
    let text = fs::read_to_string(fv_dir(git, prev)?.join(spec)).unwrap_or_default();
    let (_, mut fills) = skeleton::regions(&text);
    // Actions that no longer exist lose their fills; every other region carries over.
    fills.retain(|id, _| {
        !id.contains('_') || group.actions.iter().any(|a| &a.name == id) || id.ends_with("_undo")
    });
    Ok(fills)
}

fn validate(git: &Git, root: &Path, groups: &[Group], map: &FvMap) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    for group in groups {
        let spec = group.spec();
        let Ok(text) = fs::read_to_string(root.join(&spec)) else {
            problems.push(format!("{spec}: missing; run fv extract"));
            continue;
        };
        if skeleton::skeleton_of(&text) != group.skeleton {
            problems.push(format!("{spec}: text outside the fill regions changed; edit only between `fill` and `end` lines (or rerun fv extract --fresh)"));
        }
        let (_, fills) = skeleton::regions(&text);
        for (id, body) in &fills {
            if id != "added" && !skeleton::filled(body) {
                problems.push(format!("{spec}: region `{id}` is empty"));
            }
            if body.contains(skeleton::STALE) {
                problems.push(format!("{spec}: region `{id}` is stale: check it against the code, then delete its `stale:` line"));
            }
        }
        for promise in &group.promises {
            if promise.hint.is_some()
                && fills.get(&promise.name).is_some_and(|b| b.trim() == "TRUE")
            {
                problems.push(format!("{spec}: promise {} is TRUE", promise.name));
            }
        }
        // A recheck guard only matters if the effect it guards reads it.
        for guard in group.guards.iter().filter(|g| g.kind == "recheck") {
            let action = guard.name.trim_start_matches("Recheck_");
            if !fills.get(action).is_some_and(|b| b.contains(&guard.name)) {
                problems.push(format!(
                    "{spec}: the effect of {action} must use {} for its status condition",
                    guard.name
                ));
            }
        }
        for p in skeleton::added_promises(&fills) {
            if group.promises.iter().any(|q| q.name == p.name) {
                problems.push(format!(
                    "{spec}: added promise {} has a suggested promise's name",
                    p.name
                ));
            }
        }
    }
    for a in &map.assumptions {
        if a.stale {
            problems.push(format!(
                "assumption \"{}\" cites changed code; check it and clear `stale`",
                a.text
            ));
        }
        let ok = git
            .show(&map.head, &a.cite.path)
            .is_some_and(|s| (1..=s.lines().count()).contains(&a.cite.line));
        if !ok {
            problems.push(format!(
                "assumption \"{}\": {}:{} is not a line at head",
                a.text, a.cite.path, a.cite.line
            ));
        }
    }
    Ok(problems)
}

/// One everystate run.
struct Config {
    group: String,
    module: String,
    file: String,
    text: String,
    kind: ConfigKind,
}

enum ConfigKind {
    /// Checks one promise with every guard on.
    Main { promise: String },
    /// Checks one promise with every guard off. A group's guards-off configs must break at
    /// least one promise; otherwise the model does not depend on its guards.
    Mutation { promise: String },
}

impl Config {
    fn key(&self) -> String {
        format!("{}/{}", self.group, self.file)
    }
}

fn configs(root: &Path, groups: &[Group]) -> Result<Vec<Config>> {
    let mut out = Vec::new();
    for group in groups {
        let text = fs::read_to_string(root.join(group.spec())).unwrap_or_default();
        let (_, fills) = skeleton::regions(&text);
        let mut promises = group.promises.clone();
        promises.extend(skeleton::added_promises(&fills));
        let cfg = |off: &[&str], checks: &[&skeleton::Promise]| {
            let mut s = String::from("SPECIFICATION Spec\n");
            if !group.guards.is_empty() {
                s.push_str("CONSTANTS\n");
                for g in &group.guards {
                    let value = if off.contains(&g.name.as_str()) {
                        "FALSE"
                    } else {
                        "TRUE"
                    };
                    s.push_str(&format!("  {} = {value}\n", g.name));
                }
            }
            s.push_str("INVARIANT TypeOK\n");
            for p in checks {
                s.push_str(&format!(
                    "{} {}\n",
                    if p.property { "PROPERTY" } else { "INVARIANT" },
                    p.name
                ));
            }
            s.push_str("CHECK_DEADLOCK FALSE\n");
            s
        };
        for p in &promises {
            out.push(Config {
                group: group.id.clone(),
                module: group.module.clone(),
                file: format!("{}.{}.cfg", group.module, p.name),
                text: cfg(&[], &[p]),
                kind: ConfigKind::Main {
                    promise: p.name.clone(),
                },
            });
        }
        let guards: Vec<&str> = group.guards.iter().map(|g| g.name.as_str()).collect();
        if !guards.is_empty() {
            for p in &promises {
                out.push(Config {
                    group: group.id.clone(),
                    module: group.module.clone(),
                    file: format!("{}.no-guards.{}.cfg", group.module, p.name),
                    text: cfg(&guards, &[p]),
                    kind: ConfigKind::Mutation {
                        promise: p.name.clone(),
                    },
                });
            }
        }
    }
    Ok(out)
}
