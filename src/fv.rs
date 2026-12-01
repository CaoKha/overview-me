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
const MAX_HOLES: usize = 40;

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
    /// The shape of each modelled group: drafted by `fv extract`, edited by the model.
    #[serde(default)]
    plans: Vec<Plan>,
    /// Runs of the real code that follow a violation's trace, recorded after `fv render`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    replays: Vec<Replay>,
}

/// A test or script that drove the real code through one violation's trace, step by step.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Replay {
    /// The group, such as `g1`.
    group: String,
    /// The violated promise.
    promise: String,
    /// The trace id `fv render` prints for the violation. A replay of another trace (or of none)
    /// is ignored.
    #[serde(default)]
    trace: String,
    /// Whether the real code broke the promise the way the trace does. `false` makes the
    /// violation a model error: the model is wrong until its fills match the code.
    reproduced: bool,
    /// The test or script, as `path:line`.
    test: String,
    /// The command that runs it.
    command: String,
}

/// Which processes a group models, how their statements merge into steps, and which promises
/// it checks. `fv validate` checks every choice against the code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Plan {
    group: String,
    processes: Vec<PlannedProcess>,
    promises: Vec<String>,
    /// Why this model needs more than 40 regions to fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    oversize: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PlannedProcess {
    /// A candidate process root, as `facts.json` lists it.
    root: String,
    copies: u32,
    /// Statement ids (`root#k`) per step, in code order. One step is one atomic action.
    steps: Vec<Vec<String>>,
    /// Statement ids left out of the model, with why they cannot affect the promises.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    dropped: BTreeMap<String, String>,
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
    /// Every process the plan may use, with its statement ids.
    candidates: Vec<Candidate>,
    #[serde(skip)]
    plan: Plan,
    /// Why the map's plan for this group is rejected.
    #[serde(skip)]
    problems: Vec<String>,
    actions: Vec<skeleton::Action>,
    guards: Vec<skeleton::Guard>,
    promises: Vec<skeleton::Promise>,
    #[serde(skip)]
    skeleton: String,
    #[serde(skip)]
    holes: usize,
    /// Critical promises, all promises, changed statements: the order groups are modelled in.
    #[serde(skip)]
    rank: (usize, usize, usize),
}

/// A process the plan may model, as the model reads it in `facts.json`.
#[derive(Clone, Serialize)]
struct Candidate {
    root: String,
    #[serde(flatten)]
    cite: Cite,
    statements: Vec<CandidateStatement>,
}

#[derive(Clone, Serialize)]
struct CandidateStatement {
    id: String,
    #[serde(flatten)]
    cite: Cite,
    operation: String,
    table: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    transaction: Option<String>,
    locking: bool,
    changed: bool,
}

impl Group {
    fn spec(&self) -> String {
        format!("{}/{}.tla", self.id, self.module)
    }

    fn too_big(&self) -> bool {
        let reason = self.plan.oversize.as_deref().unwrap_or_default();
        self.holes > MAX_HOLES && reason.trim().is_empty()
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
fn build(git: &Git, rules: &Rules, base: &str, head: &str, plans: &[Plan]) -> Result<Vec<Group>> {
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
    let processes = statement::processes(git, head, &files, &statements)?;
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
        let rest: Vec<usize> = partners.iter().skip(2).copied().collect();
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
        let omitted: Vec<statement::Process> = rest
            .iter()
            .map(|&i| {
                let mut p = processes[i].clone();
                p.copies = 1;
                p.steps.retain(|s| {
                    statements[s.statement]
                        .all()
                        .any(|x| shared.contains(x.table.as_str()))
                });
                p
            })
            .filter(|p| !p.steps.is_empty())
            .collect();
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
        let has_timeout = times_out(&members, &transactions);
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
            candidates: Vec::new(),
            plan: Plan {
                group: String::new(),
                processes: Vec::new(),
                promises: Vec::new(),
                oversize: None,
            },
            problems: Vec::new(),
            actions: Vec::new(),
            guards: Vec::new(),
            promises: Vec::new(),
            skeleton: String::new(),
            holes: 0,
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
        // Two roots with the same name (`run` in two files) get distinct names in plans and specs.
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for p in group.processes.iter_mut().chain(group.omitted.iter_mut()) {
            let n = seen.entry(root_of(p)).or_default();
            *n += 1;
            if *n > 1 {
                p.source.cite.symbol = format!("{}_{n}", root_of(p));
            }
        }
        let pool: Vec<statement::Process> = group
            .processes
            .iter()
            .chain(&group.omitted)
            .cloned()
            .collect();
        group.candidates = pool
            .iter()
            .map(|p| Candidate {
                root: root_of(p),
                cite: p.source.cite.clone(),
                statements: p
                    .steps
                    .iter()
                    .enumerate()
                    .map(|(k, step)| {
                        let st = &statements[step.statement];
                        CandidateStatement {
                            id: format!("{}#{}", root_of(p), k + 1),
                            cite: st.source.cite.clone(),
                            operation: st
                                .all()
                                .map(|x| format!("{} {}", x.operation, x.table))
                                .collect::<Vec<_>>()
                                .join("; "),
                            table: st.table.clone(),
                            transaction: step.transaction.clone(),
                            locking: st.all().any(|x| x.lock.is_some()),
                            changed: changed(st),
                        }
                    })
                    .collect(),
            })
            .collect();
        let allowed = |facts: &[&str], processes: &[statement::Process]| {
            let mut names: Vec<_> = kinds
                .iter()
                .filter(|k| facts.contains(&k.when.as_str()))
                .map(|k| k.name.clone())
                .collect();
            if times_out(processes, &transactions) {
                names.push(TERMINATES.to_owned());
            }
            names
        };
        let mut draft = draft_plan(group, &statements);
        draft.promises = allowed(&group.facts, &group.processes);
        let stored = plans.iter().find(|p| p.group == group.id);
        let mut plan = stored.unwrap_or(&draft).clone();
        let mut problems = Vec::new();
        let (mut merged, mut modelled) = match apply_plan(&plan, &pool, &statements) {
            Ok(applied) => applied,
            Err(errors) => {
                problems.extend(
                    errors
                        .into_iter()
                        .map(|e| format!("plan {}: {e}", group.id)),
                );
                // The skeleton still follows the draft, so the model sees a valid shape.
                apply_plan(&draft, &pool, &statements).unwrap_or_default()
            }
        };
        let chosen: Vec<Kind> = kinds
            .iter()
            .filter(|k| plan.promises.contains(&k.name))
            .cloned()
            .collect();
        let terminates = plan.promises.iter().any(|p| p == TERMINATES);
        let generate = |merged: &[_], modelled: &[_], facts: &[_]| {
            skeleton::generate(&skeleton::Input {
                module: &group.module,
                head,
                statements: merged,
                transactions: &transactions,
                processes: modelled,
                timestamps: !group.timestamps.is_empty(),
                kinds: &chosen,
                facts,
                terminates,
            })
        };
        let count_holes = |text: &str| {
            text.lines()
                .filter(|line| line.trim_start().starts_with(skeleton::FILL))
                .count()
        };
        let mut facts = facts_of(&merged, &modelled, &group.timestamps);
        let mut generated = generate(&merged, &modelled, &facts);
        let mut holes = count_holes(&generated.text);
        'condense: while stored.is_none() && holes > MAX_HOLES {
            let mut dropped = false;
            for (i, p) in group.processes.iter().enumerate() {
                for k in 0..p.steps.len() {
                    let sid = format!("{}#{}", plan.processes[i].root, k + 1);
                    if plan.processes[i].dropped.contains_key(&sid) {
                        continue;
                    }
                    let mut trial = plan.clone();
                    let planned = &mut trial.processes[i];
                    let id = |k| format!("{}#{}", planned.root, k + 1);
                    planned.dropped.insert(
                        sid,
                        "auto: no other modelled process or promise uses it".to_owned(),
                    );
                    let kept =
                        (0..p.steps.len()).filter(|&k| !planned.dropped.contains_key(&id(k)));
                    planned.steps = default_steps(p, &statements, kept);
                    let Ok((trial_statements, trial_processes)) =
                        apply_plan(&trial, &pool, &statements)
                    else {
                        continue;
                    };
                    let trial_facts =
                        facts_of(&trial_statements, &trial_processes, &group.timestamps);
                    let names = allowed(&trial_facts, &trial_processes);
                    if trial.promises.iter().any(|name| !names.contains(name)) {
                        continue;
                    }
                    dropped = true;
                    plan = trial;
                    merged = trial_statements;
                    modelled = trial_processes;
                    facts = trial_facts;
                    generated = generate(&merged, &modelled, &facts);
                    holes = count_holes(&generated.text);
                    if holes <= MAX_HOLES {
                        break 'condense;
                    }
                }
            }
            // A later drop can make an earlier statement safe to drop on the next pass.
            if !dropped {
                break;
            }
        }
        let names = allowed(&facts, &modelled);
        for name in plan.promises.iter().filter(|name| !names.contains(name)) {
            problems.push(format!(
                "plan {}: promise {name} needs facts the planned steps no longer have",
                group.id
            ));
        }
        if plan.promises.is_empty() {
            problems.push(format!("plan {}: no promise to check", group.id));
        }
        if plan
            .oversize
            .as_deref()
            .is_some_and(|r| r.trim().is_empty())
        {
            problems.push(format!("plan {}: oversize needs a reason", group.id));
        }
        group.processes = modelled;
        group.statements = merged;
        group.facts = facts;
        group.plan = plan;
        group.problems = problems;
        group.actions = generated.actions;
        group.guards = generated.guards;
        group.promises = generated.promises;
        group.skeleton = generated.text;
        group.holes = holes;
        if group.too_big() {
            group.problems.push(format!(
                "plan {}: {holes} regions to fill, over the cap of {MAX_HOLES}: drop statements the promises do not read, merge steps the code makes atomic, or set \"oversize\": \"<reason>\" in the plan",
                group.id
            ));
        }
    }
    Ok(groups)
}

/// The liveness promise the CLI writes itself when a modelled transaction has a lock timeout.
const TERMINATES: &str = "Terminates";

/// Whether a modelled transaction (or a scoped helper joining one) sets a lock timeout.
fn times_out(processes: &[statement::Process], transactions: &[statement::Transaction]) -> bool {
    processes.iter().flat_map(|p| &p.steps).any(|s| {
        s.transaction.iter().chain(&s.scope).any(|id| {
            transactions
                .iter()
                .any(|t| Some(t.id.as_str()) == id.split('@').next() && !t.timeouts.is_empty())
        })
    })
}

/// A symbol without its container: `Class.method` → `method`.
fn short_symbol(symbol: &str) -> &str {
    symbol.rsplit('.').next().unwrap_or(symbol)
}

/// A process's name in plans and specs: its root symbol.
fn root_of(p: &statement::Process) -> String {
    let name = short_symbol(&p.source.cite.symbol);
    skeleton::ident(if name.is_empty() { "proc" } else { name })
}

/// Why a planned step is not one atomic action in the code, if it is not. A step is one
/// statement, or consecutive statements in one transaction where a locking statement comes only
/// first (its wait starts the step) and a statement that reads without its own lock comes only
/// last (another transaction can commit right after it, so writes using what it read are a
/// later step).
fn step_problem(
    p: &statement::Process,
    statements: &[statement::Statement],
    step: &[usize],
) -> Option<String> {
    if step.len() <= 1 {
        return None;
    }
    if step.windows(2).any(|w| w[1] != w[0] + 1) {
        return Some("its statements are not consecutive".to_owned());
    }
    let tx = &p.steps[step[0]].transaction;
    if tx.is_none() || step.iter().any(|&k| &p.steps[k].transaction != tx) {
        return Some("it spans more than one transaction".to_owned());
    }
    for (i, &k) in step.iter().enumerate() {
        let st = &statements[p.steps[k].statement];
        let locking = st.all().any(|x| x.lock.is_some());
        if i > 0 && locking {
            return Some(format!(
                "line {} takes a lock after the step's first statement",
                st.source.cite.line
            ));
        }
        // A lock covers only the rows it names, so any read without its own lock can see a
        // commit that lands right after it.
        if i + 1 < step.len() && !locking && st.all().any(|x| x.kind == "read") {
            return Some(format!(
                "line {} reads {} without a lock, so it must end its step",
                st.source.cite.line, st.table
            ));
        }
    }
    None
}

/// The largest steps `step_problem` allows, greedily in code order.
fn default_steps(
    p: &statement::Process,
    statements: &[statement::Statement],
    kept: impl IntoIterator<Item = usize>,
) -> Vec<Vec<String>> {
    let mut steps: Vec<Vec<usize>> = Vec::new();
    for k in kept {
        if let Some(last) = steps.last_mut() {
            let mut grown = last.clone();
            grown.push(k);
            if step_problem(p, statements, &grown).is_none() {
                *last = grown;
                continue;
            }
        }
        steps.push(vec![k]);
    }
    let root = root_of(p);
    steps
        .into_iter()
        .map(|step| {
            step.into_iter()
                .map(|k| format!("{root}#{}", k + 1))
                .collect()
        })
        .collect()
}

/// The plan `fv extract` drafts: the selected processes, the largest atomic steps, no drops.
fn draft_plan(group: &Group, statements: &[statement::Statement]) -> Plan {
    Plan {
        group: group.id.clone(),
        processes: group
            .processes
            .iter()
            .map(|p| PlannedProcess {
                root: root_of(p),
                copies: p.copies,
                steps: default_steps(p, statements, 0..p.steps.len()),
                dropped: BTreeMap::new(),
            })
            .collect(),
        promises: Vec::new(),
        oversize: None,
    }
}

/// The processes and merged statements a plan describes: each planned step becomes one
/// statement whose parts are the step's statements, so the skeleton has one action per step.
fn apply_plan(
    plan: &Plan,
    pool: &[statement::Process],
    statements: &[statement::Statement],
) -> std::result::Result<(Vec<statement::Statement>, Vec<statement::Process>), Vec<String>> {
    let mut errors = Vec::new();
    // Tables each planned process uses through the statements it keeps.
    let kept_tables = |planned: &PlannedProcess| -> BTreeSet<String> {
        pool.iter()
            .find(|p| root_of(p) == planned.root)
            .into_iter()
            .flat_map(|p| p.steps.iter().enumerate())
            .filter(|(k, _)| {
                !planned
                    .dropped
                    .contains_key(&format!("{}#{}", planned.root, k + 1))
            })
            .flat_map(|(_, s)| statements[s.statement].all())
            .map(|s| s.table.clone())
            .collect()
    };
    let used: Vec<BTreeSet<String>> = plan.processes.iter().map(kept_tables).collect();
    // Tables some kept statement writes: a read of one of them can gate a kept write.
    let written: BTreeSet<String> = plan
        .processes
        .iter()
        .filter_map(|planned| {
            pool.iter()
                .find(|p| root_of(p) == planned.root)
                .map(|p| (planned, p))
        })
        .flat_map(|(planned, p)| {
            p.steps
                .iter()
                .enumerate()
                .filter(move |(k, _)| {
                    !planned
                        .dropped
                        .contains_key(&format!("{}#{}", planned.root, k + 1))
                })
                .flat_map(|(_, s)| statements[s.statement].all())
        })
        .filter(|s| s.kind == "write")
        .map(|s| s.table.clone())
        .collect();
    let mut merged = Vec::new();
    let mut processes = Vec::new();
    if !(1..=3).contains(&plan.processes.len()) {
        errors.push("model one to three processes".to_owned());
    }
    for (pi, planned) in plan.processes.iter().enumerate() {
        let Some(p) = pool.iter().find(|p| root_of(p) == planned.root) else {
            errors.push(format!("{} is not a candidate process", planned.root));
            continue;
        };
        if !(p.copies..=2).contains(&planned.copies) {
            errors.push(format!(
                "{}: copies must be {} to 2 (fewer copies can hide its race with itself)",
                planned.root, p.copies
            ));
        }
        let id = |k: usize| format!("{}#{}", planned.root, k + 1);
        let index: BTreeMap<String, usize> = (0..p.steps.len()).map(|k| (id(k), k)).collect();
        let mut seen = BTreeSet::new();
        let mut steps = Vec::new();
        for step in &planned.steps {
            let mut ks = Vec::new();
            for sid in step {
                match index.get(sid) {
                    Some(&k) if seen.insert(k) => ks.push(k),
                    Some(_) => errors.push(format!("{sid} is planned twice")),
                    None => errors.push(format!("{sid} is not a statement of {}", planned.root)),
                }
            }
            if ks.is_empty() {
                errors.push(format!("{}: empty step", planned.root));
                continue;
            }
            if let Some(why) = step_problem(p, statements, &ks) {
                errors.push(format!("step [{}] is not atomic: {why}", step.join(", ")));
            }
            steps.push(ks);
        }
        for (sid, reason) in &planned.dropped {
            let Some(&k) = index.get(sid) else {
                errors.push(format!(
                    "dropped {sid} is not a statement of {}",
                    planned.root
                ));
                continue;
            };
            if !seen.insert(k) {
                errors.push(format!("{sid} is both planned and dropped"));
            }
            if reason.trim().is_empty() {
                errors.push(format!("dropped {sid} needs a reason"));
            }
            // A write matters when its own second copy, or another planned process, can see it.
            let seen_elsewhere = |table: &str| {
                planned.copies > 1
                    || used
                        .iter()
                        .enumerate()
                        .any(|(j, t)| j != pi && t.contains(table))
            };
            if statements[p.steps[k].statement].all().any(|x| {
                x.lock.is_some()
                    || (x.kind == "write" && seen_elsewhere(&x.table))
                    || (x.kind == "read" && written.contains(&x.table))
            }) {
                errors.push(format!(
                    "{sid} takes a lock, writes a table another modelled process uses, or reads a table a kept statement writes, so it cannot be dropped"
                ));
            }
        }
        for k in (0..p.steps.len()).filter(|k| !seen.contains(k)) {
            errors.push(format!("{} is neither planned nor dropped", id(k)));
        }
        if steps.windows(2).any(|w| w[1][0] < w[0][0]) {
            errors.push(format!("{}: steps are not in code order", planned.root));
        }
        let mut process = p.clone();
        process.copies = planned.copies;
        process.steps = steps
            .iter()
            .map(|ks| {
                let first = &p.steps[ks[0]];
                let mut st = statements[first.statement].clone();
                st.parts = ks
                    .iter()
                    .flat_map(|&k| statements[p.steps[k].statement].all())
                    .skip(1)
                    .map(|x| statement::Statement {
                        parts: Vec::new(),
                        ..x.clone()
                    })
                    .collect();
                merged.push(st);
                statement::Step {
                    statement: merged.len() - 1,
                    transaction: first.transaction.clone(),
                    scope: ks.iter().find_map(|&k| p.steps[k].scope.clone()),
                    number: ks[0] + 1,
                }
            })
            .collect();
        processes.push(process);
    }
    if errors.is_empty() {
        Ok((merged, processes))
    } else {
        Err(errors)
    }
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
    let groups = modelled(
        build(git, rules, &map.base, &map.head, &map.plans)?,
        &map.also,
    );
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
    // A map that exists but does not parse is an error, not a reason to redraft every plan.
    let map_file = fv_dir(git, &head)?.join("fv-map.json");
    let old: Option<FvMap> = if map_file.exists() && !fresh {
        Some(read_json::<FvMap>(&map_file)?).filter(|m| m.base == base && m.head == head)
    } else {
        None
    };
    let candidates = build(
        git,
        rules,
        &base,
        &head,
        old.as_ref().map_or(&[][..], |m| &m.plans),
    )?;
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
    let mut map = old.unwrap_or_else(|| FvMap {
        base: base.clone(),
        head: head.clone(),
        assumptions: Vec::new(),
        also: Vec::new(),
        plans: Vec::new(),
        replays: Vec::new(),
    });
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
    // Keep the model's plans; draft one for each newly modelled group.
    map.plans = groups.iter().map(|g| g.plan.clone()).collect();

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
        if group.too_big() {
            continue;
        }
        let path = dir.join(group.spec());
        fs::create_dir_all(path.parent().context("spec has no folder")?)?;
        let text = if let Some((prev, changes, facts)) = &previous {
            let mut fills = carried(git, prev, facts, group)?;
            for action in &group.actions {
                let changed = std::iter::once((&action.cite.path, action.cite.line, action.end))
                    .chain(action.parts.iter().map(|(p, a, b)| (p, *a, *b)))
                    .any(|(path, a, b)| (a..=b).any(|l| changes.changed(path, l)));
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
            // Regenerate from the (possibly edited) plan and keep the fills by region id.
            let (_, fills) = skeleton::regions(&fs::read_to_string(&path)?);
            skeleton::fill(&group.skeleton, &fills)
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
        for p in &group.plan.processes {
            println!(
                "  plan {} x{}: {} steps, {} dropped",
                p.root,
                p.copies,
                p.steps.len(),
                p.dropped.len()
            );
        }
        for problem in &group.problems {
            println!("  {problem}");
        }
        println!("  regions {} (cap {MAX_HOLES})", group.holes);
        if group.too_big() {
            println!("  too big: no spec written");
        } else {
            println!("  spec {}", dir.join(group.spec()).display());
        }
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
    println!(
        "Review each group's plan in the map (facts.json lists every candidate statement); after editing it, rerun this extract. Then fill each spec's regions and run:"
    );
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
        problems.extend(group.problems.iter().cloned());
        if group.too_big() {
            continue;
        }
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
            let code = |body: &String| {
                body.lines()
                    .map(|l| l.split("\\*").next().unwrap_or_default())
                    .any(|l| l.contains(&guard.name))
            };
            if !fills.get(action).is_some_and(code) {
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
        // A liveness promise is about the timeout: switch timeouts off and keep the locks, or
        // nothing waits. A safety promise is about the locks and rechecks.
        for p in &promises {
            let off: Vec<&str> = group
                .guards
                .iter()
                .filter(|g| (g.kind == "timeout") == p.property)
                .map(|g| g.name.as_str())
                .collect();
            if off.is_empty() {
                continue;
            }
            out.push(Config {
                group: group.id.clone(),
                module: group.module.clone(),
                file: format!("{}.no-guards.{}.cfg", group.module, p.name),
                text: cfg(&off, &[p]),
                kind: ConfigKind::Mutation {
                    promise: p.name.clone(),
                },
            });
        }
    }
    Ok(out)
}
