//! Draft, validate and check TLA+ models from the fixed PR concurrency catalogue.

mod detect;
mod report;
mod results;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::git::Git;
use crate::rules::Rules;
use crate::symbols;

#[derive(Subcommand)]
pub enum Command {
    /// Scan committed code, draft the FV map and generate the catalogue's TLA+ files.
    Extract {
        #[arg(long)]
        base: String,
        #[arg(long)]
        head: String,
        /// Previous head for marking actions with changed citations.
        #[arg(long)]
        from: Option<String>,
        /// Replace the map, discarding any model edits.
        #[arg(long)]
        fresh: bool,
    },
    /// Check the FV map, citations and generated files.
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
    let root = path.parent().context("FV map has no parent folder")?;
    let catalogue = Catalogue::load()?;
    let scan = scan_map(git, rules, &map)?;
    let problems = validate(git, root, &catalogue, &scan, &map)?;
    if !problems.is_empty() {
        for problem in problems {
            eprintln!("{problem}");
        }
        return Ok(false);
    }
    match command {
        Command::Validate { .. } => println!("ok"),
        Command::Check { .. } => return results::check(git, root, &map),
        Command::Render { fresh, .. } => report::render(git, root, &catalogue, &scan, &map, fresh)?,
        Command::Extract { .. } => unreachable!(),
    }
    Ok(true)
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "FV map v1")]
struct FvMap {
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    base: String,
    #[schemars(regex(pattern = r"^[0-9a-f]{40}$"))]
    head: String,
    catalogue: String,
    groups: Vec<Group>,
    promises: Vec<Promise>,
    actions: Vec<Action>,
    constants: Vec<Constant>,
    configs: Vec<Config>,
    assumptions: Vec<Assumption>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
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
    source: Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Severity {
    Critical,
    High,
    Medium,
    Low,
}

impl Severity {
    fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Source {
    Catalogue,
    Added,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Action {
    module: String,
    group: String,
    name: String,
    cites: Vec<Cite>,
    stale: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Cite {
    path: String,
    line: usize,
    symbol: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Constant {
    module: String,
    group: String,
    name: String,
    value: Scalar,
    from: String,
    #[serde(rename = "override")]
    adjustment: Option<Override>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Override {
    value: Scalar,
    reason: String,
    cite: Cite,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Config {
    group: String,
    file: String,
    kind: Kind,
    expect: Option<i32>,
    breaks: Option<String>,
}

impl Config {
    fn module(&self) -> &str {
        self.file.split('.').next().unwrap_or_default()
    }

    fn key(&self) -> String {
        format!("{}/{}", self.group, self.file)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Main,
    Mutation,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Assumption {
    text: String,
    worst: String,
}

#[derive(Deserialize)]
struct Catalogue {
    version: String,
    modules: Vec<Module>,
}

#[derive(Deserialize)]
struct Module {
    name: String,
    triggers: Vec<String>,
    actions: BTreeMap<String, Vec<String>>,
    constants: BTreeMap<String, ConstantRule>,
    promises: BTreeMap<String, Severity>,
    #[serde(default)]
    properties: Vec<String>,
    mutation: Option<Mutation>,
    assumption: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ConstantRule {
    Pattern(String),
    Bound(u32),
}

#[derive(Deserialize)]
struct Mutation {
    name: String,
    constants: BTreeMap<String, Scalar>,
    expect: i32,
    breaks: String,
}

impl Catalogue {
    fn load() -> Result<Self> {
        serde_json::from_str(include_str!("../fv-promises.json")).context("reading FV catalogue")
    }

    fn module(&self, name: &str) -> Result<&Module> {
        self.modules
            .iter()
            .find(|m| m.name == name)
            .with_context(|| format!("unknown catalogue module {name}"))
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

    fn configs(&self, group: &str) -> Vec<Config> {
        let mut configs = vec![Config {
            group: group.to_owned(),
            file: format!("{}.cfg", self.name),
            kind: Kind::Main,
            expect: None,
            breaks: None,
        }];
        if let Some(m) = &self.mutation {
            configs.push(Config {
                group: group.to_owned(),
                file: format!("{}.{}.cfg", self.name, m.name),
                kind: Kind::Mutation,
                expect: Some(m.expect),
                breaks: Some(m.breaks.clone()),
            });
        }
        configs
    }

    fn cfg(&self, config: &Config, constants: &BTreeMap<&str, Scalar>) -> String {
        use std::fmt::Write as _;
        let mut text = "SPECIFICATION Spec\nCONSTANTS\n".to_owned();
        let mutation = self
            .mutation
            .as_ref()
            .filter(|_| config.kind == Kind::Mutation);
        for (name, value) in constants {
            let value = mutation
                .and_then(|m| m.constants.get(*name))
                .unwrap_or(value);
            let _ = writeln!(text, "  {name} = {value}");
        }
        let mut invariants = vec!["TypeOK"];
        // A mutation can break more than one invariant. Check its target first.
        if let Some(m) = mutation.filter(|m| !self.properties.contains(&m.breaks)) {
            invariants.push(&m.breaks);
        }
        for name in self.promises.keys() {
            if !self.properties.contains(name) && !invariants.contains(&name.as_str()) {
                invariants.push(name);
            }
        }
        let _ = writeln!(text, "INVARIANTS {}", invariants.join(" "));
        for name in &self.properties {
            let _ = writeln!(text, "PROPERTY {name}");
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

fn extract(
    git: &Git,
    rules: &Rules,
    base: &str,
    head: &str,
    from: Option<&str>,
    fresh: bool,
) -> Result<PathBuf> {
    let (base, head) = (git.rev(base)?, git.rev(head)?);
    let scan = detect::scan(git, rules, &base, &head)?;
    let catalogue = Catalogue::load()?;
    let mut expected = draft(&catalogue, &scan);
    let root = git.store()?.join(format!("{head}.fv"));
    let path = root.join("fv-map.json");
    let kept = !fresh && path.exists();
    let mut map = if kept {
        read_json(&path)?
    } else {
        draft(&catalogue, &scan)
    };
    if kept {
        ensure!(
            map.base == base && map.head == head,
            "map uses a different base or head; run fv extract --fresh to replace it"
        );
    }
    if let Some(from) = from {
        let changed = crate::facts::changed_head_lines(git, &git.rev(from)?, &head)?;
        for action in &mut map.actions {
            action.stale = action.cites.iter().any(|cite| {
                changed
                    .get(&cite.path)
                    .is_some_and(|ranges| ranges.iter().any(|range| range.contains(&cite.line)))
            });
        }
    }
    for constant in &mut expected.constants {
        constant.adjustment = map
            .constants
            .iter()
            .find(|c| same_constant(c, constant))
            .and_then(|c| c.adjustment.clone());
    }
    fs::create_dir_all(&root)?;
    for (name, content) in generated(&catalogue, &expected)? {
        let file = root.join(name);
        fs::create_dir_all(file.parent().context("generated file has no parent")?)?;
        fs::write(file, content)?;
    }
    write_json(&root.join("facts.json"), &scan.facts)?;
    if !kept || from.is_some() {
        write_json(&path, &map)?;
    }
    println!("{} {}", if kept { "Kept" } else { "Wrote" }, path.display());
    for group in &expected.groups {
        println!("{}: {}", group.id, group.files.join(", "));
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
        for module in &group.modules {
            let promises: Vec<_> = expected
                .promises
                .iter()
                .filter(|p| p.group == group.id && &p.module == module)
                .map(|p| p.name.as_str())
                .collect();
            println!("  {module}: {}", promises.join(", "));
        }
    }
    Ok(path)
}

fn draft(catalogue: &Catalogue, scan: &detect::Scan) -> FvMap {
    let facts = &scan.facts;
    let mut map = FvMap {
        base: facts.base.clone(),
        head: facts.head.clone(),
        catalogue: catalogue.version.clone(),
        groups: Vec::new(),
        promises: Vec::new(),
        actions: Vec::new(),
        constants: Vec::new(),
        configs: Vec::new(),
        assumptions: Vec::new(),
    };
    for (index, files) in facts.groups.iter().enumerate() {
        let id = format!("g{}", index + 1);
        let detections: Vec<_> = facts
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
            group.modules.push(module.name.clone());
            map.configs.extend(module.configs(&id));
            map.promises
                .extend(module.promises.iter().map(|(name, &severity)| Promise {
                    name: name.clone(),
                    severity,
                    module: module.name.clone(),
                    group: id.clone(),
                    source: Source::Catalogue,
                }));
            let updates: Vec<_> = detections
                .iter()
                .copied()
                .filter(|h| match module.name.as_str() {
                    "SettleOnce" => h.pattern == "status-settle",
                    "RmwProgress" => h.pattern == "rmw-progress",
                    _ => false,
                })
                .collect();
            let related_read = |read: &detect::Detection, update: &detect::Detection| {
                read.cite.path == update.cite.path
                    && read.cite.symbol == update.cite.symbol
                    && read.cite.line <= update.cite.line
                    && read.table == update.table
            };
            map.actions
                .extend(module.actions.iter().map(|(name, patterns)| {
                    let cites: BTreeSet<_> = evidence
                        .iter()
                        .filter(|h| {
                            patterns.contains(&h.pattern)
                                && (name != "Read"
                                    || updates.is_empty()
                                    || updates.iter().any(|u| related_read(h, u)))
                        })
                        .map(|h| h.cite.clone())
                        .collect();
                    Action {
                        module: module.name.clone(),
                        group: id.clone(),
                        name: name.clone(),
                        cites: cites.into_iter().collect(),
                        stale: false,
                    }
                }));
            for (name, rule) in &module.constants {
                let (value, from) = match rule {
                    ConstantRule::Bound(value) => {
                        (Scalar::Number(*value), "catalogue bound".to_owned())
                    }
                    ConstantRule::Pattern(pattern) => {
                        let hits: Vec<_> = detections
                            .iter()
                            .copied()
                            .filter(|h| h.pattern == *pattern)
                            .collect();
                        let found = if pattern == "row-lock" && module.name == "SettleOnce" {
                            !evidence.iter().any(|h| h.pattern == "unlocked-settle")
                        } else {
                            !hits.is_empty()
                        };
                        let from = if found {
                            hits.iter()
                                .filter(|h| {
                                    updates.is_empty()
                                        || pattern != "row-lock"
                                        || updates.iter().any(|u| related_read(h, u))
                                })
                                .map(|h| format!("{pattern} {}:{}", h.cite.path, h.cite.line))
                                .collect::<Vec<_>>()
                                .join(", ")
                        } else {
                            format!("{pattern} not detected for every modeled operation")
                        };
                        (Scalar::Bool(found), from)
                    }
                };
                map.constants.push(Constant {
                    module: module.name.clone(),
                    group: id.clone(),
                    name: name.clone(),
                    value,
                    from,
                    adjustment: None,
                });
            }
            if let Some(assumption) = &module.assumption {
                map.assumptions.push(Assumption {
                    text: format!("{id} {}. {assumption}", module.name),
                    worst: String::new(),
                });
            }
        }
        map.groups.push(group);
    }
    map
}

fn same_constant(a: &Constant, b: &Constant) -> bool {
    a.module == b.module && a.group == b.group && a.name == b.name
}

fn constants_for<'a>(map: &'a FvMap, config: &Config) -> BTreeMap<&'a str, Scalar> {
    map.constants
        .iter()
        .filter(|c| c.group == config.group && c.module == config.module())
        .map(|c| {
            (
                c.name.as_str(),
                c.adjustment.as_ref().map_or(c.value, |a| a.value),
            )
        })
        .collect()
}

fn generated(catalogue: &Catalogue, map: &FvMap) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for config in &map.configs {
        let module = catalogue.module(config.module())?;
        files.insert(
            format!("{}/{}.tla", config.group, module.name),
            module.tla()?.to_owned(),
        );
        files.insert(
            config.key(),
            module.cfg(config, &constants_for(map, config)),
        );
    }
    Ok(files)
}

fn scan_map(git: &Git, rules: &Rules, map: &FvMap) -> Result<detect::Scan> {
    ensure!(
        crate::validate::is_sha(&map.base)
            && crate::validate::is_sha(&map.head)
            && git.rev(&map.base)? == map.base
            && git.rev(&map.head)? == map.head,
        "FV map needs full base and head commit IDs"
    );
    detect::scan(git, rules, &map.base, &map.head)
}

fn validate(
    git: &Git,
    root: &Path,
    catalogue: &Catalogue,
    scan: &detect::Scan,
    map: &FvMap,
) -> Result<Vec<String>> {
    let mut expected = draft(catalogue, scan);
    let mut problems = Vec::new();
    if map.catalogue != expected.catalogue || map.groups != expected.groups {
        problems.push("groups or catalogue version differ from extraction".to_owned());
    }
    if map
        .promises
        .iter()
        .filter(|p| p.source == Source::Catalogue)
        .ne(&expected.promises)
    {
        problems
            .push("required catalogue promises or severities differ from extraction".to_owned());
    }
    if map.configs != expected.configs {
        problems
            .push("main configurations or required mutations differ from the catalogue".to_owned());
    }
    if map.actions.len() != expected.actions.len()
        || map.actions.iter().zip(&expected.actions).any(|(a, b)| {
            a.module != b.module || a.group != b.group || a.name != b.name || a.cites != b.cites
        })
    {
        problems.push("actions or citations differ from extraction".to_owned());
    }
    if map.constants.len() != expected.constants.len()
        || map
            .constants
            .iter()
            .zip(&expected.constants)
            .any(|(a, b)| !same_constant(a, b) || a.value != b.value || a.from != b.from)
    {
        problems.push("inferred constants differ from extraction".to_owned());
    }
    for assumption in &expected.assumptions {
        if !map.assumptions.iter().any(|a| a.text == assumption.text) {
            problems.push(format!(
                "missing catalogue assumption '{}'",
                assumption.text
            ));
        }
    }
    let mut cites = BTreeSet::new();
    for a in &map.actions {
        if a.stale {
            problems.push(format!(
                "{}/{}.{} has stale citations; review them and extract --fresh",
                a.group, a.module, a.name
            ));
        }
        cites.extend(&a.cites);
    }
    for c in &map.constants {
        let Some(o) = &c.adjustment else { continue };
        if o.reason.trim().is_empty()
            || !matches!((c.value, o.value), (Scalar::Bool(_), Scalar::Bool(_)))
        {
            problems.push(format!(
                "{}/{}.{} override needs a reason and a boolean inferred constant",
                c.group, c.module, c.name
            ));
        }
        cites.insert(&o.cite);
        if let Some(c) = expected
            .constants
            .iter_mut()
            .find(|candidate| same_constant(candidate, c))
        {
            c.adjustment = Some(o.clone());
        }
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
    for (name, want) in generated(catalogue, &expected)? {
        if fs::read_to_string(root.join(&name)).as_deref().ok() != Some(&want) {
            problems.push(format!(
                "{name} differs from the catalogue; run fv extract to regenerate"
            ));
        }
    }
    let mut added = BTreeSet::new();
    for p in map.promises.iter().filter(|p| p.source == Source::Added) {
        let id =
            |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !p.module.starts_with("Added")
            || !id(&p.module)
            || !id(&p.name)
            || !expected.groups.iter().any(|g| g.id == p.group)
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

fn configs(map: &FvMap) -> Vec<Config> {
    let mut configs = map.configs.clone();
    let added: BTreeSet<_> = map
        .promises
        .iter()
        .filter(|p| p.source == Source::Added)
        .map(|p| (&p.group, &p.module))
        .collect();
    configs.extend(added.into_iter().map(|(group, module)| Config {
        group: group.clone(),
        file: format!("{module}.cfg"),
        kind: Kind::Main,
        expect: None,
        breaks: None,
    }));
    configs
}
