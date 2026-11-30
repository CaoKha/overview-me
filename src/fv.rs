//! Draft, validate and check TLA+ models from the fixed PR concurrency catalogue.

mod detect;
mod report;
mod results;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::findings::Severity;
use crate::git::Git;
use crate::rules::Rules;
use crate::symbols;

#[derive(Subcommand)]
pub enum Command {
    /// Scan committed code and write the facts and editable FV map.
    Extract {
        #[arg(long)]
        base: String,
        #[arg(long)]
        head: String,
        /// Previous head for carrying model edits and marking changed citations.
        #[arg(long, conflicts_with = "fresh")]
        from: Option<String>,
        /// Replace the editable map, discarding any model edits.
        #[arg(long)]
        fresh: bool,
    },
    /// Check the editable FV map and citations.
    Validate { map: PathBuf },
    /// Generate and check every configuration with everystate, reusing unchanged results.
    Check { map: PathBuf },
    /// Write the standalone report with prose slots.
    Render {
        map: PathBuf,
        /// Replace the report, discarding filled slots.
        #[arg(long)]
        fresh: bool,
    },
}

pub fn run(git: &Git, rules: &Rules, command: Command) -> Result<bool> {
    let path = match &command {
        Command::Extract {
            base,
            head,
            from,
            fresh,
        } => {
            extract(git, rules, base, head, from.as_deref(), *fresh)?;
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
    let patterns = detect::Patterns::load()?;
    let catalogue = Catalogue::load(&patterns)?;
    let scan = detect::scan(git, rules, &map.base, &map.head, &patterns)?;
    let model = draft(&catalogue, &scan, &map);
    let problems = validate(git, root, &model, &map)?;
    if !problems.is_empty() {
        for problem in problems {
            eprintln!("{problem}");
        }
        return Ok(false);
    }
    match command {
        Command::Validate { .. } => println!("ok"),
        Command::Check { .. } => return results::check(git, root, &catalogue, &model, &map),
        Command::Render { fresh, .. } => {
            report::render(git, root, &catalogue, &scan, &model, &map, fresh)?
        }
        Command::Extract { .. } => unreachable!(),
    }
    Ok(true)
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "FV map")]
struct FvMap {
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    base: String,
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    head: String,
    overrides: BTreeMap<String, Override>,
    assumptions: Vec<Assumption>,
    added: Vec<Promise>,
}

#[derive(Debug)]
struct Group {
    id: String,
    files: Vec<String>,
    modules: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Promise {
    name: String,
    module: String,
    group: String,
    severity: Severity,
}

#[derive(Debug)]
struct Action {
    module: String,
    group: String,
    name: String,
    cites: BTreeSet<Cite>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Cite {
    path: String,
    line: usize,
    symbol: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum Scalar {
    Bool(bool),
    Number(u32),
}

impl std::fmt::Display for Scalar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bool(true) => f.write_str("TRUE"),
            Self::Bool(false) => f.write_str("FALSE"),
            Self::Number(value) => write!(f, "{value}"),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Override {
    value: bool,
    reason: String,
    cite: Cite,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stale: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Assumption {
    text: String,
    cite: Cite,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stale: bool,
}

struct Config<'a> {
    group: String,
    file: String,
    mutation: Option<&'a Mutation>,
}

impl Config<'_> {
    fn module(&self) -> &str {
        self.file.split('.').next().unwrap_or_default()
    }

    fn promise(&self) -> Option<&str> {
        self.mutation.map(|m| m.breaks.as_str()).or_else(|| {
            self.file
                .strip_suffix(".cfg")?
                .split_once('.')
                .map(|(_, name)| name)
        })
    }

    fn key(&self) -> String {
        format!("{}/{}", self.group, self.file)
    }
}

#[derive(Deserialize)]
struct Catalogue {
    version: String,
    modules: Vec<Module>,
}

#[derive(Deserialize)]
struct Module {
    name: String,
    #[cfg(test)]
    description: String,
    triggers: Vec<String>,
    anchor: Option<String>,
    actions: BTreeMap<String, ActionRule>,
    constants: BTreeMap<String, ConstantRule>,
    promises: BTreeMap<String, PromiseRule>,
    #[serde(default)]
    mutations: Vec<Mutation>,
    assumptions: Vec<String>,
}

#[derive(Deserialize)]
struct ActionRule {
    #[cfg(test)]
    description: String,
    #[serde(flatten)]
    evidence: Evidence,
}

#[derive(Deserialize)]
struct Evidence {
    patterns: Vec<String>,
    #[serde(default)]
    scope: Scope,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Scope {
    #[default]
    Group,
    Anchor,
}

impl Evidence {
    fn matches(&self, hit: &detect::Detection, anchors: &[&detect::Detection]) -> bool {
        self.patterns.contains(&hit.pattern) && self.in_scope(hit, anchors)
    }

    fn in_scope(&self, hit: &detect::Detection, anchors: &[&detect::Detection]) -> bool {
        match self.scope {
            Scope::Group => true,
            Scope::Anchor => anchors.iter().any(|a| hit.at_anchor(a)),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ConstantRule {
    Fixed(Scalar),
    Detected {
        #[serde(flatten)]
        evidence: Evidence,
        absent_if: Option<String>,
    },
}

#[derive(Deserialize)]
struct PromiseRule {
    severity: Severity,
    #[cfg(test)]
    text: String,
    impact: String,
    #[serde(default)]
    property: bool,
}

#[derive(Deserialize)]
struct Mutation {
    name: String,
    constants: BTreeMap<String, Scalar>,
    breaks: String,
}

impl Catalogue {
    fn load(patterns: &detect::Patterns) -> Result<Self> {
        let catalogue: Self = serde_json::from_str(include_str!("../fv-promises.json"))
            .context("reading FV catalogue")?;
        catalogue.validate(patterns)?;
        Ok(catalogue)
    }

    fn validate(&self, patterns: &detect::Patterns) -> Result<()> {
        for module in &self.modules {
            let constants = module.constants.values().filter_map(|c| match c {
                ConstantRule::Detected {
                    evidence,
                    absent_if,
                } => Some((evidence, absent_if)),
                ConstantRule::Fixed(_) => None,
            });
            let ids = module
                .triggers
                .iter()
                .chain(module.anchor.iter())
                .chain(module.actions.values().flat_map(|a| &a.evidence.patterns))
                .chain(constants.flat_map(|(e, a)| e.patterns.iter().chain(a)));
            for id in ids {
                ensure!(
                    patterns.knows(id),
                    "{} references unknown FV rule {id}",
                    module.name
                );
            }
            for mutation in &module.mutations {
                ensure!(
                    module.promises.contains_key(&mutation.breaks),
                    "{}.{} breaks unknown promise {}",
                    module.name,
                    mutation.name,
                    mutation.breaks
                );
                for constant in mutation.constants.keys() {
                    ensure!(
                        module.constants.contains_key(constant),
                        "{}.{} changes unknown constant {constant}",
                        module.name,
                        mutation.name
                    );
                }
            }
        }
        Ok(())
    }

    fn module(&self, name: &str) -> Result<&Module> {
        self.modules
            .iter()
            .find(|m| m.name == name)
            .with_context(|| format!("unknown catalogue module {name}"))
    }

    #[cfg(test)]
    fn documentation(&self) -> String {
        let mut text = String::from(
            "<!-- Generated from fv-promises.json. Run UPDATE_SCHEMA=1 cargo test fv::tests. -->\n\n             # TLA+ catalogue\n\n             `overview-me fv extract` selects modules from detections in each file group.              `overview-me fv check` writes one config per promise and includes the finite `TypeOK`              invariant in every config. Each config disables deadlock checking so a completed              model can stop. A type failure or a mutation that misses its target is a model error.\n\n             The scanner reads committed non-test code. A detected lock or status update connects              files that share its table. A scheduled retry can also connect to code it imports.              Confirm transaction scope and guards against the cited code before interpreting a result.              A cited override can change an inferred boolean.\n",
        );
        for module in &self.modules {
            let _ = writeln!(text, "\n## {}\n\n{}\n", module.name, module.description);
            let triggers = module
                .triggers
                .iter()
                .map(|t| format!("`{t}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(text, "Required detections are {triggers}.\n\n### Actions\n");
            for (name, rule) in &module.actions {
                let _ = writeln!(text, "- `{name}`. {}", rule.description);
            }
            text.push_str("\n### Constants\n\n");
            for (name, rule) in &module.constants {
                match rule {
                    ConstantRule::Fixed(value) => {
                        let _ = writeln!(text, "- `{name} = {value}`");
                    }
                    ConstantRule::Detected {
                        evidence,
                        absent_if,
                    } => {
                        let ids = evidence
                            .patterns
                            .iter()
                            .map(|id| format!("`{id}`"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        let anchor = match evidence.scope {
                            Scope::Group => String::new(),
                            Scope::Anchor => format!(
                                " near `{}` on the same table and in the same symbol",
                                module.anchor.as_deref().unwrap_or_default()
                            ),
                        };
                        if let Some(id) = absent_if {
                            let _ = writeln!(
                                text,
                                "- `{name}` defaults to TRUE and becomes FALSE when `{id}` is detected{anchor}. {ids} provides positive evidence."
                            );
                        } else {
                            let _ = writeln!(text, "- `{name}` uses {ids}{anchor}.");
                        }
                    }
                }
            }
            text.push_str("\n### Promises\n\n");
            for (name, rule) in &module.promises {
                let _ = writeln!(
                    text,
                    "- `{name}` ({}). {} {}",
                    rule.severity.label().to_ascii_lowercase(),
                    rule.text,
                    rule.impact
                );
            }
            if !module.mutations.is_empty() {
                text.push_str("\n### Mutations\n\n");
                for m in &module.mutations {
                    let values = m
                        .constants
                        .iter()
                        .map(|(name, value)| format!("`{name} = {value}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let _ = writeln!(
                        text,
                        "- `{}` sets {values} and breaks `{}` with exit {}.",
                        m.name,
                        m.breaks,
                        module.expected_exit(&m.breaks)
                    );
                }
            }
            text.push_str("\n### Assumptions\n\n");
            for a in &module.assumptions {
                let _ = writeln!(text, "- {a}");
            }
        }
        text
    }
}

impl Module {
    fn tla(&self) -> Result<&'static str> {
        Ok(match self.name.as_str() {
            "SettleOnce" => include_str!("../fv-modules/SettleOnce.tla"),
            "CutoffSweep" => include_str!("../fv-modules/CutoffSweep.tla"),
            "RmwProgress" => include_str!("../fv-modules/RmwProgress.tla"),
            "SavepointLedger" => include_str!("../fv-modules/SavepointLedger.tla"),
            "LockTimeout" => include_str!("../fv-modules/LockTimeout.tla"),
            name => bail!("unknown catalogue module {name}"),
        })
    }

    fn expected_exit(&self, promise: &str) -> i32 {
        if self.promises[promise].property {
            13
        } else {
            12
        }
    }

    fn configs(&self, group: &str) -> impl Iterator<Item = Config<'_>> {
        self.promises
            .keys()
            .map(|name| (name, None))
            .chain(self.mutations.iter().map(|m| (&m.name, Some(m))))
            .map(move |(name, mutation)| Config {
                group: group.to_owned(),
                file: format!("{}.{name}.cfg", self.name),
                mutation,
            })
    }

    fn cfg(&self, config: &Config, constants: BTreeMap<&str, Scalar>) -> String {
        let mut text = "SPECIFICATION Spec\nCONSTANTS\n".to_owned();
        for (name, value) in constants {
            let _ = writeln!(text, "  {name} = {value}");
        }
        let promise = config.promise().expect("catalogue config names a promise");
        if self.promises[promise].property {
            let _ = writeln!(text, "INVARIANT TypeOK\nPROPERTY {promise}");
        } else {
            let _ = writeln!(text, "INVARIANTS TypeOK {promise}");
        }
        text.push_str("CHECK_DEADLOCK FALSE\n");
        text
    }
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

fn quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\"'\"'"))
}

fn extract(
    git: &Git,
    rules: &Rules,
    base: &str,
    head: &str,
    from: Option<&str>,
    fresh: bool,
) -> Result<PathBuf> {
    results::version()?;
    let (base, head) = (git.rev(base)?, git.rev(head)?);
    let patterns = detect::Patterns::load()?;
    let catalogue = Catalogue::load(&patterns)?;
    let scan = detect::scan(git, rules, &base, &head, &patterns)?;
    let store = git.store()?;
    let root = store.join(format!("{head}.fv"));
    let path = root.join("fv-map.json");
    let existing = !fresh && path.exists();
    let mut map = if existing {
        let map: FvMap = read_json(&path).with_context(
            || "reading the editable FV map (use --fresh to replace a previous-format map)",
        )?;
        ensure!(
            map.base == base && map.head == head,
            "map uses a different base or head; run fv extract --fresh to replace the editable map"
        );
        map
    } else {
        FvMap {
            base,
            head,
            overrides: BTreeMap::new(),
            assumptions: Vec::new(),
            added: Vec::new(),
        }
    };
    if let Some(previous) = from {
        let previous = git.rev(previous)?;
        let previous_root = store.join(format!("{previous}.fv"));
        let previous_map = previous_root.join("fv-map.json");
        let carry = !existing && previous_map.exists();
        let changes = crate::facts::changed_head_lines(git, &previous, &map.head)?;
        if carry {
            let old: FvMap = read_json(&previous_map)?;
            ensure!(
                old.head == previous,
                "previous FV map uses a different head"
            );
            map.overrides =
                carry_overrides(old.overrides, &previous_root, &scan.facts.groups, &changes)?;
            map.assumptions = old.assumptions;
        }
        let changed = |cite: &mut Cite| {
            if carry {
                changes.carry(&mut cite.path, &mut cite.line)
            } else {
                changes.changed(&cite.path, cite.line)
            }
        };
        for o in map.overrides.values_mut() {
            o.stale |= changed(&mut o.cite);
        }
        for a in &mut map.assumptions {
            a.stale |= changed(&mut a.cite);
        }
    }
    let model = draft(&catalogue, &scan, &map);
    fs::create_dir_all(&root)?;
    write_json(&root.join("facts.json"), &scan.facts)?;
    if !existing || from.is_some() {
        write_json(&path, &map)?;
    }
    println!("Editable map {}", path.display());
    for group in &model.groups {
        let folder = root.join(&group.id);
        fs::create_dir_all(&folder)?;
        println!("{}: {}", group.id, group.files.join(", "));
        println!("  Model folder {}", folder.display());
        for hit in &scan.facts.detections {
            if group.files.contains(&hit.cite.path) {
                println!(
                    "  {} {}:{}{}",
                    hit.pattern,
                    hit.cite.path,
                    hit.cite.line,
                    hit.table
                        .as_ref()
                        .map_or_else(String::new, |t| format!(" ({t})"))
                );
            }
        }
        for name in &group.modules {
            let module = catalogue.module(name)?;
            let promises: Vec<_> = module.promises.keys().map(String::as_str).collect();
            println!("  {name}: {}", promises.join(", "));
            for constant in module.constants.keys() {
                let key = format!("{}/{name}/{constant}", group.id);
                if let Some(value @ Scalar::Bool(_)) = model.constants.get(&key) {
                    println!("    {key} = {value}");
                }
            }
        }
    }
    for problem in stale_edits(&map) {
        println!("{problem}");
    }
    let arg = quote(&path);
    println!(
        "overview-me fv validate {arg}\noverview-me fv check {arg}\noverview-me fv render {arg}"
    );
    Ok(path)
}

// Group numbers are assigned from sorted paths and can move when another group is added.
fn carry_overrides(
    overrides: BTreeMap<String, Override>,
    previous: &Path,
    current: &[Vec<String>],
    changed: &crate::facts::HeadChanges,
) -> Result<BTreeMap<String, Override>> {
    if overrides.is_empty() {
        return Ok(overrides);
    }
    #[derive(Deserialize)]
    struct PreviousFacts {
        groups: Vec<Vec<String>>,
    }
    let previous: PreviousFacts = read_json(&previous.join("facts.json"))?;
    let mut carried = BTreeMap::new();
    for (key, mut adjustment) in overrides {
        let (group, constant) = key
            .split_once('/')
            .context("previous override has no group")?;
        let files = group
            .strip_prefix('g')
            .and_then(|id| id.parse::<usize>().ok())
            .and_then(|id| previous.groups.get(id.checked_sub(1)?))
            .with_context(|| format!("previous override {key} has no matching group"))?;
        let candidates: Vec<_> = current
            .iter()
            .enumerate()
            .filter(|(_, to)| {
                files
                    .iter()
                    .filter_map(|p| changed.path_at_head(p))
                    .any(|path| to.iter().any(|p| p == path))
            })
            .collect();
        let group = if let [(index, _)] = candidates.as_slice() {
            Some(*index)
        } else {
            changed
                .path_at_head(&adjustment.cite.path)
                .and_then(|path| {
                    candidates
                        .iter()
                        .find(|(_, to)| to.iter().any(|p| p == path))
                        .map(|(index, _)| *index)
                })
        };
        let next = if let Some(index) = group {
            format!("g{}/{constant}", index + 1)
        } else if changed.carry(&mut adjustment.cite.path, &mut adjustment.cite.line) {
            key
        } else {
            bail!(
                "cannot carry override {key} to a current group; use the previous map to review it"
            );
        };
        ensure!(
            carried.insert(next.clone(), adjustment).is_none(),
            "previous overrides both map to {next}; review them before carrying them forward"
        );
    }
    Ok(carried)
}

struct Model<'a> {
    groups: Vec<Group>,
    actions: Vec<Action>,
    constants: BTreeMap<String, Scalar>,
    configs: Vec<Config<'a>>,
}

fn draft<'a>(catalogue: &'a Catalogue, scan: &detect::Scan, map: &FvMap) -> Model<'a> {
    let mut model = Model {
        groups: Vec::new(),
        actions: Vec::new(),
        constants: BTreeMap::new(),
        configs: Vec::new(),
    };
    for (index, files) in scan.facts.groups.iter().enumerate() {
        let id = format!("g{}", index + 1);
        let detections: Vec<_> = scan
            .facts
            .detections
            .iter()
            .filter(|h| files.contains(&h.cite.path))
            .collect();
        let evidence: Vec<_> = scan
            .evidence
            .iter()
            .filter(|h| files.contains(&h.cite.path))
            .collect();
        let mut group = Group {
            id: id.clone(),
            files: files.clone(),
            modules: Vec::new(),
        };
        for module in &catalogue.modules {
            if !module
                .triggers
                .iter()
                .all(|t| detections.iter().any(|h| h.pattern == *t))
            {
                continue;
            }
            if module.name == "CutoffSweep"
                && !detections.iter().any(|settle| {
                    settle.pattern == "status-settle"
                        && settle.table.is_some()
                        && ["cutoff-query", "created-at-now"].iter().all(|pattern| {
                            detections
                                .iter()
                                .any(|h| h.pattern == *pattern && h.table == settle.table)
                        })
                })
            {
                continue;
            }
            group.modules.push(module.name.clone());
            model.configs.extend(module.configs(&id));
            let anchors: Vec<_> = detections
                .iter()
                .copied()
                .filter(|h| module.anchor.as_ref() == Some(&h.pattern))
                .collect();
            for (name, action) in &module.actions {
                let cites = evidence
                    .iter()
                    .filter(|h| action.evidence.matches(h, &anchors))
                    .map(|h| h.cite.clone())
                    .collect();
                model.actions.push(Action {
                    module: module.name.clone(),
                    group: id.clone(),
                    name: name.clone(),
                    cites,
                });
            }
            for (name, rule) in &module.constants {
                let value = match rule {
                    ConstantRule::Fixed(value) => *value,
                    ConstantRule::Detected {
                        evidence: rule,
                        absent_if,
                    } => Scalar::Bool(if let Some(absent) = absent_if {
                        !evidence
                            .iter()
                            .any(|h| h.pattern == *absent && rule.in_scope(h, &anchors))
                    } else {
                        evidence.iter().any(|h| rule.matches(h, &anchors))
                    }),
                };
                model
                    .constants
                    .insert(format!("{id}/{}/{name}", module.name), value);
            }
        }
        model.groups.push(group);
    }
    let added: BTreeSet<_> = map.added.iter().map(|p| (&p.group, &p.module)).collect();
    model
        .configs
        .extend(added.into_iter().map(|(group, module)| Config {
            group: group.clone(),
            file: format!("{module}.cfg"),
            mutation: None,
        }));
    model
}

fn effective_constants<'a>(
    model: &Model,
    config: &Config,
    module: &'a Module,
    map: &FvMap,
) -> BTreeMap<&'a str, Scalar> {
    module
        .constants
        .keys()
        .map(|name| {
            let key = format!("{}/{}/{name}", config.group, module.name);
            let value = config
                .mutation
                .and_then(|m| m.constants.get(name).copied())
                .or_else(|| map.overrides.get(&key).map(|o| Scalar::Bool(o.value)))
                .unwrap_or(model.constants[&key]);
            (name.as_str(), value)
        })
        .collect()
}

fn generated(
    catalogue: &Catalogue,
    model: &Model,
    map: &FvMap,
) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for config in model
        .configs
        .iter()
        .filter(|c| !c.module().starts_with("Added"))
    {
        let module = catalogue.module(config.module())?;
        files.insert(
            format!("{}/{}.tla", config.group, module.name),
            module.tla()?.to_owned(),
        );
        files.insert(
            config.key(),
            module.cfg(config, effective_constants(model, config, module, map)),
        );
    }
    Ok(files)
}

fn stale_edits(map: &FvMap) -> Vec<String> {
    let location = |c: &Cite| format!("{}:{}", c.path, c.line);
    map.overrides
        .iter()
        .filter(|(_, o)| o.stale)
        .map(|(key, o)| format!("override {key} has stale citation {}", location(&o.cite)))
        .chain(
            map.assumptions
                .iter()
                .enumerate()
                .filter(|(_, a)| a.stale)
                .map(|(i, a)| {
                    format!(
                        "assumption {} has stale citation {}",
                        i + 1,
                        location(&a.cite)
                    )
                }),
        )
        .collect()
}

fn validate(git: &Git, root: &Path, model: &Model, map: &FvMap) -> Result<Vec<String>> {
    let mut problems = stale_edits(map);
    let mut cites = BTreeSet::new();
    for (key, o) in &map.overrides {
        if o.reason.trim().is_empty() || !matches!(model.constants.get(key), Some(Scalar::Bool(_)))
        {
            problems.push(format!(
                "{key} override needs a reason and a boolean inferred constant"
            ));
        }
        cites.insert(&o.cite);
    }
    for a in &map.assumptions {
        if a.text.trim().is_empty() {
            problems.push("assumption needs text".to_owned());
        }
        cites.insert(&a.cite);
    }
    let mut files = BTreeMap::new();
    for cite in cites {
        let file = if let Some(file) = files.get(&cite.path) {
            file
        } else {
            let file = git
                .show(&map.head, &cite.path)
                .map(|source| {
                    let parsed = symbols::parse(&cite.path, &source)?;
                    Ok::<_, anyhow::Error>((source.lines().count(), parsed))
                })
                .transpose()?;
            files.entry(&cite.path).or_insert(file)
        };
        let Some((lines, parsed)) = file.as_ref().filter(|(n, _)| (1..=*n).contains(&cite.line))
        else {
            problems.push(format!(
                "{}:{} does not exist at head",
                cite.path, cite.line
            ));
            continue;
        };
        let nearby = cite.line.saturating_sub(3)..=cite.line.saturating_add(3).min(*lines);
        if !cite.symbol.is_empty()
            && !parsed.as_ref().is_some_and(|p| {
                p.symbols.iter().any(|s| {
                    s.name == cite.symbol && s.start <= *nearby.end() && s.end >= *nearby.start()
                }) || p
                    .identifiers
                    .iter()
                    .any(|i| i.name == cite.symbol && nearby.contains(&i.line))
            })
        {
            problems.push(format!(
                "{}:{} has no symbol '{}' within three lines",
                cite.path, cite.line, cite.symbol
            ));
        }
    }
    let mut added = BTreeSet::new();
    for p in &map.added {
        let id =
            |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !p.module.starts_with("Added")
            || !id(&p.module)
            || !id(&p.name)
            || !model.groups.iter().any(|g| g.id == p.group)
            || !added.insert((&p.group, &p.module, &p.name))
        {
            problems.push(format!(
                "invalid or duplicate added promise {}/{} {}",
                p.group, p.module, p.name
            ));
            continue;
        }
        let dir = root.join(&p.group);
        let cfg = fs::read_to_string(dir.join(format!("{}.cfg", p.module)));
        if !dir.join(format!("{}.tla", p.module)).is_file()
            || !cfg.is_ok_and(|text| results::declares(&text, &p.name))
        {
            problems.push(format!(
                "added promise {}/{} {} needs a .tla and a .cfg that names the promise",
                p.group, p.module, p.name
            ));
        }
    }
    Ok(problems)
}
