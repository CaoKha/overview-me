//! Model-check the concurrency design of a PR with TLA+. The agent writes the facts (processes,
//! their statements on shared state, transactions) and checks them against the code with
//! `fv extract`; the CLI groups them and writes a skeleton spec per group (one action per step,
//! transactions, locks, guards, mutations); the model fills only the marked regions (state,
//! effects, promise formulas).

mod report;
mod results;
mod schedule;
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

use crate::git::Git;
use crate::map::read_json;
use crate::rules::Rules;
use skeleton::GuardKind;
use statement::Operation;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
}

impl Severity {
    /// The word a page shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "Critical",
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }
}

#[derive(Subcommand)]
pub enum Command {
    /// Without facts: write the change's context and a facts template. With facts: check them
    /// against the code, group them, and write a TLA+ skeleton per group with regions to fill.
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
    Check {
        map: PathBuf,
        /// Check only this group (repeatable); the other groups keep their results.
        #[arg(long = "group")]
        groups: Vec<String>,
    },
    /// Write the standalone report with prose slots.
    Render {
        map: PathBuf,
        /// Replace the report, discarding filled slots.
        #[arg(long)]
        fresh: bool,
        /// Report only this group (repeatable), so an unfinished group does not block it.
        #[arg(long = "group")]
        groups: Vec<String>,
    },
}

/// A safety promise says a bad state never happens; a liveness promise says something good
/// eventually happens, such as a lock wait ending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum PromiseKind {
    Safety,
    Liveness,
}

/// A promise the PR must keep, declared by the model; its formula goes in the spec's region of
/// the same name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PlannedPromise {
    /// An identifier: `PaidOnce`.
    name: String,
    kind: PromiseKind,
    /// `critical` or `low`.
    severity: Severity,
    /// One sentence in the code's words.
    text: String,
}

const MAX_HOLES: usize = 40;

/// What the model writes besides the specs: cited assumptions.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
    /// What the model checks. A group with none fails `fv validate`.
    promises: Vec<PlannedPromise>,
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
    /// The group it is about, such as `g1`; none for an assumption every group shares. A
    /// group's assumption does not block or appear in a check or report of other groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stale: bool,
}

impl Assumption {
    /// Whether it concerns one of `groups`: a shared assumption concerns all of them.
    fn applies_to(&self, groups: &[Group]) -> bool {
        self.group
            .as_ref()
            .is_none_or(|id| groups.iter().any(|g| &g.id == id))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Cite {
    path: String,
    line: usize,
    #[serde(default)]
    symbol: String,
}

impl Cite {
    /// `path:line`.
    fn at(&self) -> String {
        format!("{}:{}", self.path, self.line)
    }
}

/// One group: the code facts, and the skeleton generated from them.
#[derive(Serialize)]
struct Group {
    id: String,
    module: String,
    files: Vec<String>,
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
    /// Changed statements, then contended tables: the order groups are modelled in.
    #[serde(skip)]
    rank: (usize, usize),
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

/// `groups.json`: what extract made of the facts.
#[derive(Serialize)]
struct Groups<'a> {
    base: &'a str,
    head: &'a str,
    groups: &'a [Group],
}

/// Groups and skeletons from checked facts: the same facts always give the same bytes.
///
/// A group starts from a process that runs a statement the PR changed (a seed), adds up to two
/// partners that write or lock a table it uses, and keeps only the steps on those tables.
fn build(facts: &statement::Loaded, head: &str, plans: &[Plan]) -> Vec<Group> {
    let statement::Loaded {
        statements,
        processes,
        transactions,
        timestamps,
    } = facts;
    let changed = |s: &statement::Statement| s.all().any(|x| x.changed);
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
                .filter(|s| s.operation.writes() || s.lock.is_some())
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
    seeds.sort_by_key(|&i| (std::cmp::Reverse(changes[i]), processes[i].cite.clone()));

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
                processes[i].cite.clone(),
            )
        });
        let rest: Vec<usize> = partners.iter().skip(2).copied().collect();
        let members: Vec<usize> = std::iter::once(seed)
            .chain(partners.into_iter().take(2))
            .collect();
        covered.extend(members.iter().copied().filter(|&i| changes[i] > 0));
        // Contended tables: the seed's writes (two copies race on them), and tables one member
        // writes or locks that another member uses.
        let mut shared: BTreeSet<&str> = strong[seed].clone();
        for &i in &members {
            shared.extend(
                strong[i]
                    .iter()
                    .copied()
                    .filter(|t| members.iter().any(|&j| j != i && touched[j].contains(t))),
            );
        }
        // A process with only its steps on the shared tables.
        let trim = |i: usize, copies: u32| {
            let mut p = processes[i].clone();
            p.copies = copies;
            p.steps.retain(|s| {
                statements[s.statement]
                    .all()
                    .any(|x| shared.contains(x.table.as_str()))
            });
            p
        };
        // Two copies of a seed that can overlap with itself; one copy of each partner keeps the
        // search small.
        let mut members: Vec<statement::Process> = members
            .iter()
            .map(|&i| {
                trim(
                    i,
                    if i == seed && processes[i].concurrent {
                        2
                    } else {
                        1
                    },
                )
            })
            .collect();
        members.sort_by(|a, b| a.cite.cmp(&b.cite));
        let omitted: Vec<statement::Process> = rest
            .iter()
            .map(|&i| trim(i, 1))
            .filter(|p| !p.steps.is_empty())
            .collect();
        let mut paths: BTreeSet<String> = members.iter().map(|p| p.cite.path.clone()).collect();
        paths.extend(
            members
                .iter()
                .flat_map(|p| &p.steps)
                .flat_map(|s| statements[s.statement].all())
                .map(|s| s.cite.path.clone()),
        );
        let timestamps: Vec<_> = timestamps
            .iter()
            .filter(|t| shared.contains(t.table.as_str()))
            .cloned()
            .collect();
        // Two seeds that reach the same changed code on the same tables make the same model.
        let signature: BTreeSet<(&str, usize)> = members
            .iter()
            .flat_map(|p| &p.steps)
            .map(|s| &statements[s.statement])
            .filter(|s| changed(s))
            .map(|s| (s.cite.path.as_str(), s.cite.line))
            .collect();
        if signature.is_empty() || signatures.contains(&signature) {
            continue;
        }
        let rank = (signature.len(), shared.len());
        signatures.insert(signature);
        groups.push(Group {
            id: String::new(),
            module: String::new(),
            files: paths.into_iter().collect(),
            statements: Vec::new(),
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
    // Most changed statements first, then the most contended tables; ties by first process.
    groups.sort_by(|a, b| {
        b.rank
            .cmp(&a.rank)
            .then_with(|| a.processes[0].cite.cmp(&b.processes[0].cite))
    });
    for (i, group) in groups.iter_mut().enumerate() {
        group.id = format!("g{}", i + 1);
        group.module = format!("G{}", i + 1);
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
                cite: p.cite.clone(),
                statements: p
                    .steps
                    .iter()
                    .map(|step| {
                        let st = &statements[step.statement];
                        CandidateStatement {
                            id: st.id.clone(),
                            cite: st.cite.clone(),
                            operation: format!("{} {}", st.operation, st.table),
                            table: st.table.clone(),
                            transaction: step.transaction.clone(),
                            locking: st.lock.is_some(),
                            changed: st.changed,
                        }
                    })
                    .collect(),
            })
            .collect();
        let draft = draft_plan(group, statements);
        let plan = plans
            .iter()
            .find(|p| p.group == group.id)
            .cloned()
            .unwrap_or_else(|| draft.clone());
        let mut problems = Vec::new();
        let (merged, modelled) = match apply_plan(&plan, &pool, statements) {
            Ok(applied) => applied,
            Err(errors) => {
                problems.extend(
                    errors
                        .into_iter()
                        .map(|e| format!("plan {}: {e}", group.id)),
                );
                // The skeleton still follows the draft, so the model sees a valid shape.
                apply_plan(&draft, &pool, statements).unwrap_or_default()
            }
        };
        problems.extend(
            promise_problems(&plan.promises)
                .into_iter()
                .map(|e| format!("plan {}: {e}", group.id)),
        );
        if plan
            .oversize
            .as_deref()
            .is_some_and(|r| r.trim().is_empty())
        {
            problems.push(format!("plan {}: oversize needs a reason", group.id));
        }
        let generated = skeleton::generate(&skeleton::Input {
            module: &group.module,
            head,
            statements: &merged,
            transactions,
            processes: &modelled,
            timestamps: !group.timestamps.is_empty(),
            promises: &plan.promises,
        });
        group.processes = modelled;
        group.statements = merged;
        group.plan = plan;
        group.problems = problems;
        group.actions = generated.actions;
        group.guards = generated.guards;
        group.promises = generated.promises;
        group.skeleton = generated.text;
        let holes = group
            .skeleton
            .lines()
            .filter(|line| line.trim_start().starts_with(skeleton::FILL))
            .count();
        group.holes = holes;
        if group.too_big() {
            group.problems.push(format!(
                "plan {}: {holes} regions to fill, over the cap of {MAX_HOLES}: drop statements the promises do not read or merge steps the code makes atomic, then rerun fv extract; or set \"oversize\": \"<reason>\" in the plan",
                group.id
            ));
        }
    }
    groups
}

/// Why a plan's promises cannot be checked: none, or one that is not a usable declaration.
fn promise_problems(promises: &[PlannedPromise]) -> Vec<String> {
    let mut problems = Vec::new();
    if promises.is_empty() {
        problems
            .push("no promise to check: add the promises this PR must keep to the plan".to_owned());
    }
    let mut names = BTreeSet::new();
    for p in promises {
        if p.name.is_empty() || skeleton::ident(&p.name) != p.name {
            problems.push(format!(
                "promise {:?}: its name must be an identifier (letters, digits, _)",
                p.name
            ));
        }
        if !names.insert(p.name.as_str()) {
            problems.push(format!("promise {} is declared twice", p.name));
        }
        if !matches!(p.severity, Severity::Critical | Severity::Low) {
            problems.push(format!(
                "promise {}: severity must be critical or low",
                p.name
            ));
        }
        if p.text.trim().is_empty() {
            problems.push(format!("promise {}: text needs one sentence", p.name));
        }
    }
    problems
}

/// A symbol without its container: `Class.method` → `method`.
fn short_symbol(symbol: &str) -> &str {
    symbol.rsplit('.').next().unwrap_or(symbol)
}

/// A process's name in plans and specs: its root, an identifier the facts check.
fn root_of(p: &statement::Process) -> String {
    p.cite.symbol.clone()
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
                st.cite.line
            ));
        }
        // A lock covers only the rows it names, so any read without its own lock can see a
        // commit that lands right after it.
        if i + 1 < step.len() && !locking && st.all().any(|x| x.operation == Operation::Read) {
            return Some(format!(
                "line {} reads {} without a lock, so it must end its step",
                st.cite.line, st.table
            ));
        }
    }
    None
}

/// The largest steps `step_problem` allows, greedily in code order.
fn default_steps(p: &statement::Process, statements: &[statement::Statement]) -> Vec<Vec<usize>> {
    let mut steps: Vec<Vec<usize>> = Vec::new();
    for k in 0..p.steps.len() {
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
    steps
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
                steps: default_steps(p, statements)
                    .into_iter()
                    .map(|step| {
                        step.into_iter()
                            .map(|k| statements[p.steps[k].statement].id.clone())
                            .collect()
                    })
                    .collect(),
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
    let found: Vec<Option<&statement::Process>> = plan
        .processes
        .iter()
        .map(|planned| pool.iter().find(|p| root_of(p) == planned.root))
        .collect();
    // The statements each planned process keeps, parts included.
    let kept: Vec<Vec<&statement::Statement>> = plan
        .processes
        .iter()
        .zip(&found)
        .map(|(planned, p)| {
            p.iter()
                .flat_map(|p| &p.steps)
                .filter(|s| !planned.dropped.contains_key(&statements[s.statement].id))
                .flat_map(|s| statements[s.statement].all())
                .collect()
        })
        .collect();
    // Tables each planned process uses through the statements it keeps.
    let used: Vec<BTreeSet<&str>> = kept
        .iter()
        .map(|k| k.iter().map(|s| s.table.as_str()).collect())
        .collect();
    // Tables some kept statement writes: a read of one of them can gate a kept write.
    let written: BTreeSet<&str> = kept
        .iter()
        .flatten()
        .filter(|s| s.operation.writes())
        .map(|s| s.table.as_str())
        .collect();
    let mut merged = Vec::new();
    let mut processes = Vec::new();
    if !(1..=3).contains(&plan.processes.len()) {
        errors.push("model one to three processes".to_owned());
    }
    for (pi, planned) in plan.processes.iter().enumerate() {
        let Some(p) = found[pi] else {
            errors.push(format!("{} is not a candidate process", planned.root));
            continue;
        };
        if !(p.copies..=2).contains(&planned.copies) {
            errors.push(format!(
                "{}: copies must be {} to 2 (fewer copies can hide its race with itself)",
                planned.root, p.copies
            ));
        }
        let id = |k: usize| statements[p.steps[k].statement].id.as_str();
        let index: BTreeMap<&str, usize> = (0..p.steps.len()).map(|k| (id(k), k)).collect();
        let mut seen = BTreeSet::new();
        let mut steps = Vec::new();
        for step in &planned.steps {
            let mut ks = Vec::new();
            for sid in step {
                match index.get(sid.as_str()) {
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
            let Some(&k) = index.get(sid.as_str()) else {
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
                    || (x.operation.writes() && seen_elsewhere(&x.table))
                    || (x.operation == Operation::Read && written.contains(x.table.as_str()))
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
                    number: first.number,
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

/// Writes JSON through a temporary file and a rename, so a reader never sees half a file and an
/// interrupted write leaves the old one.
fn write_json(path: &Path, data: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(&serde_json::to_value(data)?)?;
    bytes.push(b'\n');
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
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
        Command::Validate { map } | Command::Check { map, .. } | Command::Render { map, .. } => map,
    };
    let map: FvMap = read_json(path)?;
    let root = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(
        crate::validate::is_commit(git, &map.base) && crate::validate::is_commit(git, &map.head),
        "FV map needs full base and head commit IDs"
    );
    let facts = statement::load(git, &root.join("facts.json"), &map.base, &map.head)?;
    let mut groups = modelled(build(&facts, &map.head, &map.plans), &map.also);
    // Checking or reporting chosen groups looks at those alone: another group still being
    // filled must not block them.
    let only: Vec<String> = match &command {
        Command::Check { groups: only, .. } | Command::Render { groups: only, .. } => only.clone(),
        _ => Vec::new(),
    };
    if !only.is_empty() {
        for id in &only {
            ensure!(groups.iter().any(|g| &g.id == id), "no modelled group {id}");
        }
        groups.retain(|g| only.contains(&g.id));
    }
    let problems = validate(git, root, &groups, &map)?;
    if !problems.is_empty() {
        for problem in problems {
            eprintln!("{problem}");
        }
        return Ok(false);
    }
    match command {
        Command::Validate { .. } => println!("ok"),
        Command::Check { .. } => {
            return results::check(git, root, &configs(&groups)?, !only.is_empty());
        }
        Command::Render { fresh, .. } => {
            report::render(git, root, &groups, &configs(&groups)?, &map, fresh, &only)?;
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
    let dir = fv_dir(git, &head)?;
    fs::create_dir_all(&dir)?;
    println!("everystate {}", version.trim());
    let facts_path = dir.join("facts.json");
    if !facts_path.exists() {
        let carried = match from {
            Some(prev) => carry_facts(git, &git.rev(prev)?, &base, &head, &facts_path)?,
            None => false,
        };
        if !carried {
            write_context(git, rules, &base, &head, &dir)?;
            write_json(
                &facts_path,
                &statement::Facts {
                    base: base.clone(),
                    head: head.clone(),
                    ..Default::default()
                },
            )?;
            println!(
                "Wrote an empty {}: read the context and the code it cites, list the processes and their statements on shared state as references/cli.md says under \"The facts file\", then rerun this extract.",
                facts_path.display()
            );
            return Ok(());
        }
    }
    let facts = statement::load(git, &facts_path, &base, &head)?;
    // A map that exists but does not parse is an error, not a reason to redraft every plan.
    let map_path = dir.join("fv-map.json");
    let old: Option<FvMap> = if map_path.exists() && !fresh {
        Some(read_json::<FvMap>(&map_path)?).filter(|m| m.base == base && m.head == head)
    } else {
        None
    };
    // Fills carried from a previous head: by group file overlap, then by region id.
    let previous = from
        .map(|prev| -> Result<_> {
            let prev = git.rev(prev)?;
            let changes = crate::facts::changed_head_lines(git, &prev, &head)?;
            let dir = fv_dir(git, &prev)?;
            let groups: serde_json::Value = read_json(&dir.join("groups.json"))?;
            let map = read_json::<FvMap>(&dir.join("fv-map.json")).ok();
            Ok((prev, changes, groups, map))
        })
        .transpose()?;
    let mut candidates = build(&facts, &head, old.as_ref().map_or(&[][..], |m| &m.plans));
    // A new head's drafted plans keep the promises of the previous head's matching groups.
    if old.is_none()
        && let Some((_, _, prev_groups, Some(prev_map))) = &previous
    {
        let plans: Vec<Plan> = candidates
            .iter()
            .map(|g| {
                let mut plan = g.plan.clone();
                if let Some(id) = previous_group(prev_groups, g).and_then(|p| p["id"].as_str())
                    && let Some(old) = prev_map.plans.iter().find(|p| p.group == id)
                {
                    plan.promises.clone_from(&old.promises);
                }
                plan
            })
            .collect();
        candidates = build(&facts, &head, &plans);
    }
    write_json(
        &dir.join("groups.json"),
        &Groups {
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
    let mut map = old.unwrap_or_else(|| FvMap {
        base: base.clone(),
        head: head.clone(),
        ..FvMap::default()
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
                g.statements.len(),
                g.processes
                    .iter()
                    .map(|p| p.cite.symbol.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        })
        .collect();
    let candidates_empty = candidates.is_empty();
    let groups = modelled(candidates, &map.also);
    // Keep the model's plans; draft one for each newly modelled group.
    map.plans = groups.iter().map(|g| g.plan.clone()).collect();

    let mut stale_total = 0;
    for group in &groups {
        let path = dir.join(group.spec());
        fs::create_dir_all(path.parent().context("spec has no folder")?)?;
        let text = if let Some((prev, changes, groups, _)) = &previous {
            let mut fills = carried(git, prev, groups, group)?;
            for action in &group.actions {
                let changed = std::iter::once((&action.cite.path, action.cite.line, action.end))
                    .chain(action.parts.iter().map(|(p, a, b)| (p, *a, *b)))
                    .any(|(path, a, b)| changes.changed(path, a, b));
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
    if let Some((_, changes, _, Some(old))) = previous
        && map.assumptions.is_empty()
    {
        for mut a in old.assumptions {
            a.stale = changes.carry(&mut a.cite.path, &mut a.cite.line);
            // Group ids are ranks of this head, not names: a carried assumption is shared until
            // someone scopes it again.
            a.group = None;
            map.assumptions.push(a);
        }
    }
    write_json(&map_path, &map)?;

    println!(
        "Checked {}; wrote {}",
        facts_path.display(),
        dir.join("groups.json").display()
    );
    if candidates_empty {
        println!(
            "No group: no listed process runs a changed statement that writes or locks shared state."
        );
    }
    for group in &groups {
        println!("{}: {}", group.id, group.files.join(", "));
        for p in &group.processes {
            println!(
                "  process {} {}:{} ({}, {} copies, {} retries, {} statements)",
                p.cite.symbol,
                p.cite.path,
                p.cite.line,
                p.start,
                p.copies,
                p.retries,
                p.steps.len()
            );
        }
        for p in &group.omitted {
            println!(
                "  not modelled {} {}:{}",
                p.cite.symbol, p.cite.path, p.cite.line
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
                "  promise {} ({}, {})",
                p.name,
                p.severity.label().to_lowercase(),
                if p.property { "liveness" } else { "safety" }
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
        let spec = dir.join(group.spec());
        if group.too_big() {
            println!(
                "  too big: shrink the plan before filling {}",
                spec.display()
            );
        } else {
            println!("  spec {}", spec.display());
        }
    }
    for (id, steps, roots) in &rest {
        println!("not modelled: {id} ({steps} steps; {roots}); add it with --group {id}");
    }
    if stale_total > 0 {
        println!(
            "{stale_total} carried fills cite changed lines: review them and delete their `stale:` line"
        );
    }
    let map = shell_quote(&map_path);
    println!(
        "Review each group's plan in the map and declare its promises (groups.json lists each group's candidate statements); after editing it, rerun this extract. Then fill each spec's regions and run:"
    );
    println!("  overview-me fv validate {map}");
    println!("  overview-me fv check {map}");
    println!("  overview-me fv render {map}");
    Ok(())
}

/// The previous head's group (in its `groups.json`) that shares the most files with `group`.
fn previous_group<'a>(
    groups: &'a serde_json::Value,
    group: &Group,
) -> Option<&'a serde_json::Value> {
    groups["groups"]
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
        })
}

/// Fills of the previous head's group that shares the most files with `group`.
fn carried(
    git: &Git,
    prev: &str,
    groups: &serde_json::Value,
    group: &Group,
) -> Result<BTreeMap<String, String>> {
    let Some(best) = previous_group(groups, group) else {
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
    let was_action = |id: &str| {
        best["actions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|a| a["name"].as_str() == Some(id))
    };
    fills.retain(|id, _| !was_action(id) || group.actions.iter().any(|a| &a.name == id));
    Ok(fills)
}

/// Seeds `facts.json` at `head` from the facts of a previous head, each citation moved to where
/// its line is now. Returns false when the previous head has no facts.
fn carry_facts(git: &Git, prev: &str, base: &str, head: &str, path: &Path) -> Result<bool> {
    let old = fv_dir(git, prev)?.join("facts.json");
    if !old.exists() {
        return Ok(false);
    }
    let mut facts: statement::Facts = read_json(&old)?;
    statement::carry(
        &mut facts,
        &crate::facts::changed_head_lines(git, prev, head)?,
    );
    base.clone_into(&mut facts.base);
    head.clone_into(&mut facts.head);
    write_json(path, &facts)?;
    println!("Carried the facts of {prev} to {}", path.display());
    Ok(true)
}

/// One changed symbol in `context.json`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ContextSymbol<'a> {
    node: &'a str,
    symbol: &'a str,
    sites: Vec<String>,
    /// No caller found in the repo: a route, command, job, handler or exported API.
    entry_point: bool,
    /// Changed and unchanged code that calls it, as `symbol at path:line`.
    called_by: Vec<String>,
    /// Changed symbols it calls.
    calls: Vec<&'a str>,
    hunks: Vec<&'a crate::facts::Unit>,
}

/// `context.json`: the change as the CLI sees it without reading any framework: the hunks of
/// `base...head` under their enclosing symbols, the calls between those symbols, their callers
/// and entry points. The same code finds them as for the pr-overview map and flow.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeContext<'a> {
    base: &'a str,
    head: &'a str,
    symbols: &'a [ContextSymbol<'a>],
    /// Unchanged code the changed symbols call.
    depends_on: &'a [crate::flow::Link],
    deleted: &'a [String],
    test_files: &'a [String],
}

fn write_context(git: &Git, rules: &Rules, base: &str, head: &str, dir: &Path) -> Result<()> {
    let changes = crate::facts::changes_in(git, rules, base, head, None)?;
    let map = crate::extract::draft_map(git, &changes, base, head)?;
    let flow = crate::flow::build(git, rules, &map, &changes)?;
    let symbols: Vec<ContextSymbol> = map
        .nodes
        .iter()
        .map(|n| {
            let id = n.id.as_str();
            let symbol_of = |id: &str| {
                map.nodes
                    .iter()
                    .find(|m| m.id == id)
                    .map_or("", |m| &m.symbol)
            };
            let called_by = map
                .edges
                .iter()
                .filter(|e| e.to == id)
                .map(|e| format!("{} at {}", symbol_of(&e.from), e.at.join(", ")))
                .chain(
                    flow.callers
                        .iter()
                        .filter(|l| l.nodes.iter().any(|x| x == id))
                        .map(|l| format!("{} at {}", l.symbol, l.at)),
                )
                .collect();
            ContextSymbol {
                node: id,
                symbol: &n.symbol,
                sites: n
                    .sites
                    .iter()
                    .map(|s| format!("{}:{}-{}", s.file, s.start, s.end))
                    .collect(),
                entry_point: flow
                    .entry_points
                    .iter()
                    .any(|l| l.symbol.split(' ').next() == Some(id)),
                called_by,
                calls: map
                    .edges
                    .iter()
                    .filter(|e| e.from == id)
                    .map(|e| e.to.as_str())
                    .collect(),
                hunks: changes
                    .units
                    .iter()
                    .filter(|u| {
                        n.sites
                            .iter()
                            .any(|s| s.file == u.file && s.start <= u.start && u.end <= s.end)
                    })
                    .collect(),
            }
        })
        .collect();
    let path = dir.join("context.json");
    write_json(
        &path,
        &ChangeContext {
            base,
            head,
            symbols: &symbols,
            depends_on: &flow.depends_on,
            deleted: &changes.deleted,
            test_files: &changes.test_files,
        },
    )?;
    println!("Wrote {}", path.display());
    for s in &symbols {
        let callers = if s.entry_point {
            "entry point".to_owned()
        } else {
            format!("called by {}", s.called_by.join("; "))
        };
        println!(
            "  {} {} {} ({callers})",
            s.node,
            s.symbol,
            s.sites.join(", ")
        );
    }
    Ok(())
}

fn validate(git: &Git, root: &Path, groups: &[Group], map: &FvMap) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    for group in groups {
        problems.extend(group.problems.iter().cloned());
        if group.too_big() {
            // Report the cap before asking the user to fill any regions.
            continue;
        }
        let spec = group.spec();
        let Ok(text) = fs::read_to_string(root.join(&spec)) else {
            problems.push(format!("{spec}: missing; run fv extract"));
            continue;
        };
        let (skel, fills) = skeleton::regions(&text);
        if skel != group.skeleton {
            problems.push(format!("{spec}: text outside the fill regions changed; edit only between `fill` and `end` lines (or rerun fv extract --fresh)"));
        }
        for (id, body) in &fills {
            if !skeleton::filled(body) {
                problems.push(format!("{spec}: region `{id}` is empty"));
            }
            if body.contains(skeleton::STALE) {
                problems.push(format!("{spec}: region `{id}` is stale: check it against the code, then delete its `stale:` line"));
            }
        }
        for promise in &group.promises {
            if fills.get(&promise.name).is_some_and(|b| b.trim() == "TRUE") {
                problems.push(format!("{spec}: promise {} is TRUE", promise.name));
            }
        }
        // A recheck guard only matters if the effect it guards reads it.
        for guard in group.guards.iter().filter(|g| g.kind == GuardKind::Recheck) {
            let action = guard.name.trim_start_matches("Recheck_");
            let code = |body: &String| {
                body.lines()
                    .map(|l| l.split("\\*").next().unwrap_or_default())
                    .any(|l| l.contains(&guard.name))
            };
            if !fills.get(action).is_some_and(code) {
                problems.push(format!(
                    "{spec}: the effect of {action} must use {} for its recheck",
                    guard.name
                ));
            }
        }
    }
    for a in map.assumptions.iter().filter(|a| a.applies_to(groups)) {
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
    /// The one promise it checks.
    promise: String,
    /// Every guard off rather than on. A group's guards-off configs must break at least one
    /// promise; otherwise the model does not depend on its guards.
    mutation: bool,
}

impl Config {
    fn key(&self) -> String {
        format!("{}/{}", self.group, self.file)
    }
}

fn configs(groups: &[Group]) -> Result<Vec<Config>> {
    let mut out = Vec::new();
    for group in groups {
        let promises = &group.promises;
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
        for p in promises {
            out.push(Config {
                group: group.id.clone(),
                module: group.module.clone(),
                file: format!("{}.{}.cfg", group.module, p.name),
                text: cfg(&[], &[p]),
                promise: p.name.clone(),
                mutation: false,
            });
        }
        // A liveness promise is about the timeout: switch timeouts off and keep the locks, or
        // nothing waits. A safety promise is about the locks and rechecks.
        for p in promises {
            let off: Vec<&str> = group
                .guards
                .iter()
                .filter(|g| (g.kind == GuardKind::Timeout) == p.property)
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
                promise: p.name.clone(),
                mutation: true,
            });
        }
    }
    Ok(out)
}
