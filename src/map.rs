//! The change map convention (version 1). These types are the schema: `schema/change-map.schema.json`
//! is generated from them.

use std::path::Path;

use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A spec-linked map of one change, stored at `<git-common-dir>/overview-me/<head-sha>.json`.
/// Tests never become nodes: a criterion names the tests that prove it, and `touchedByTest` is a computed hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[schemars(title = "Change map v1")]
pub struct ChangeMap {
    /// Always 1.
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    /// Folder-level draft: flows and page slots stay at module granularity.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grouped: bool,
    /// The folder grouping a grouped draft used, so a rerun with other settings writes a new draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grouping: Option<Grouping>,
    /// Only this repo-relative path is covered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Full sha of the base commit; the change is `base...head`.
    #[schemars(pattern(r"^[0-9a-f]{40}$"))]
    pub base: String,
    /// Full sha of the head commit.
    #[schemars(pattern(r"^[0-9a-f]{40}$"))]
    pub head: String,
    /// Path of the spec the criteria come from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<String>,
    pub criteria: Vec<Criterion>,
    #[schemars(length(min = 1))]
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Every node id once, in reading order.
    pub tour: Vec<String>,
    /// What a careful reader could miss, most important first. Empty means nothing qualifies.
    #[serde(default)]
    #[schemars(length(max = 5))]
    pub callouts: Vec<Callout>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Grouping {
    pub depth: u32,
    pub split: Vec<String>,
}

/// One thing a careful reader could miss, at a place inside one node's sites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Callout {
    pub tag: CalloutTag,
    /// The node it is about.
    #[schemars(pattern(r"^N[0-9]+$"))]
    pub node: String,
    /// Path relative to the repo root; with `line`, inside one of the node's sites.
    pub file: String,
    #[schemars(range(min = 1))]
    pub line: u32,
    /// One sentence: what a reader could miss, and when it matters.
    #[schemars(length(min = 1))]
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CalloutTag {
    /// Changes a contract that an existing caller, user or stored data relies on.
    Breaking,
    /// Touches auth, input checks, secrets or permissions.
    Security,
    /// Needs a deploy order, a backfill or a data change.
    Migration,
    /// Depends on timing or ordering between concurrent work.
    Race,
    /// Changes the cost of a hot path, a query or a loop.
    Perf,
    /// Anything else that is easy to misread.
    Subtle,
}

/// One thing the change claims to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Criterion {
    #[schemars(pattern(r"^REF-[0-9]+$"))]
    pub id: String,
    #[schemars(length(min = 1))]
    pub text: String,
    /// `<spec file>#<heading-slug>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(pattern(r"^.+#[a-z0-9-]+$"))]
    pub spec_ref: Option<String>,
    pub status: Status,
    /// The tests that prove this criterion. Empty means untested.
    pub tests: Vec<TestRef>,
}

/// A test declaration at head: the line of `test(`/`it(`/`describe(` or `#[test]`, and its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TestRef {
    /// Path relative to the repo root.
    pub file: String,
    #[schemars(range(min = 1))]
    pub line: u32,
    /// The test's name: the string passed to `test(`, or the function name.
    #[schemars(length(min = 1))]
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Implemented,
    /// Some of the logic lives outside this diff.
    Partial,
    /// Claimed, but no code in the diff does it.
    Missing,
}

/// A group of changed code that reads as one stop: one symbol, or the same edit at several sites.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Node {
    #[schemars(pattern(r"^N[0-9]+$"))]
    pub id: String,
    #[schemars(length(min = 1))]
    pub symbol: String,
    /// The flow section this node is drawn in: a short name for its part of the system, such as
    /// `api`, `db` or `billing`. Draft lanes are folders of the change; the Label step renames
    /// them to what that part of the system is and may regroup them.
    #[schemars(length(min = 1, max = 24))]
    pub lane: String,
    pub risk: Risk,
    /// One line: what changed and why.
    #[schemars(length(min = 1))]
    pub caption: String,
    /// Criterion ids this node implements.
    pub criteria: Vec<String>,
    /// Computed hint: a changed test file references the node's exported symbol. Not proof.
    pub touched_by_test: bool,
    /// The main site first. Empty only for a node that just deletes or moves files.
    pub sites: Vec<Site>,
    /// Deleted non-test files this node explains; each deleted file is in exactly one node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deletions: Vec<Deletion>,
    /// Pure moves (no content change) this node explains; each listed move is in exactly one node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renames: Vec<Rename>,
}

/// A file moved without content changes (or moved into a test path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    /// Path at the base.
    pub from: String,
    /// Path at head.
    pub to: String,
}

/// A file removed by the change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Deletion {
    /// Path relative to the repo root, as it was at the base.
    pub file: String,
}

/// A range of changed lines on the head side; start and end are changed lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Site {
    /// Path relative to the repo root.
    pub file: String,
    #[schemars(range(min = 1))]
    pub start: u32,
    #[schemars(range(min = 1))]
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    /// Number of reference sites reaching declarations in the target module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<usize>,
    /// The first references behind the edge, as `path:line` at head.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at: Vec<String>,
}

/// Reference sites kept per edge.
pub const MAX_AT: usize = 3;

/// Adds a reference site unless `at` is full or already has it.
pub(crate) fn push_at(at: &mut Vec<String>, site: String) {
    if at.len() < MAX_AT && !at.contains(&site) {
        at.push(site);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Calls,
    Implements,
    Uses,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    #[default]
    Read,
    Skim,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Skim => "skim",
        }
    }
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&data).with_context(|| format!("parsing {}", path.display()))
}

/// Writes pretty JSON with a final newline, keeping the struct's key order.
pub(crate) fn write_json_pretty(path: &Path, data: &impl Serialize) -> Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(data)? + "\n")
        .with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The checked-in schema must match the types. `UPDATE_SCHEMA=1 cargo test` rewrites it.
    #[test]
    fn schema_file_is_up_to_date() {
        crate::testutil::check_schema::<ChangeMap>("schema/change-map.schema.json");
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let json = r#"{"version":1,"base":"a","head":"b","criteria":[],"nodes":[],"edges":[],"tour":[],"extra":1}"#;
        let err = serde_json::from_str::<ChangeMap>(json).expect_err("extra key must fail");
        assert!(err.to_string().contains("unknown field `extra`"), "{err}");
    }
}
