//! The change map convention (version 1). These types are the schema: `schema/change-map.schema.json`
//! is generated from them.

use std::path::Path;

use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A map of one change, stored at `<git-common-dir>/overview-me/<head-sha>.json`.
/// Tests never become nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[schemars(title = "Change map v1")]
pub struct ChangeMap {
    /// Always 1.
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    /// Only this repo-relative path is covered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Full sha of the base commit; the change is `base...head`.
    #[schemars(pattern(r"^[0-9a-f]{40}$"))]
    pub base: String,
    /// Full sha of the head commit.
    #[schemars(pattern(r"^[0-9a-f]{40}$"))]
    pub head: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Every node id once, in reading order.
    pub tour: Vec<String>,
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
    /// `api`, `db` or `billing`.
    #[schemars(length(min = 1, max = 24))]
    pub lane: String,
    pub risk: Risk,
    /// One line: what changed and why.
    #[schemars(length(min = 1))]
    pub caption: String,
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
    /// The first references behind the edge, as `path:line` at head.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at: Vec<String>,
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

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&data).with_context(|| format!("parsing {}", path.display()))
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
        let json =
            r#"{"version":1,"base":"a","head":"b","nodes":[],"edges":[],"tour":[],"extra":1}"#;
        let err = serde_json::from_str::<ChangeMap>(json).expect_err("extra key must fail");
        assert!(err.to_string().contains("unknown field `extra`"), "{err}");
    }
}
