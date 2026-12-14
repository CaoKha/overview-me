//! Rules for test paths and limits for lanes.

use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

const DEFAULT_RULES: &str = include_str!("../rules.json");

/// Longest lane name, in characters.
pub const LANE_MAX: usize = 24;
/// Maximum distinct lanes in a change map.
pub const MAX_LANES: usize = 5;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Rules {
    test_globs: Vec<String>,
    // Older custom rules include these drafting settings.
    #[serde(rename = "storeGlobs", default)]
    _store_globs: Option<serde::de::IgnoredAny>,
    #[serde(rename = "risk", default)]
    _risk: Option<serde::de::IgnoredAny>,
}

impl Rules {
    /// Loads rules from `path`, or the built-in `rules.json`.
    ///
    /// # Errors
    /// When the file cannot be read or does not match the rules format.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let text = match path {
            Some(p) => {
                std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?
            }
            None => DEFAULT_RULES.to_owned(),
        };
        serde_json::from_str(&text).context("parsing rules")
    }

    pub fn is_test(&self, file: &str) -> bool {
        any_glob(&self.test_globs, file)
    }
}

fn any_glob(globs: &[String], file: &str) -> bool {
    globs.iter().any(|g| glob_match(g, file))
}

/// Matches `/`-separated globs: `**` spans any number of segments, `*` any run inside one.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pat: Vec<&str> = pattern.split('/').collect();
    let segs: Vec<&str> = path.split('/').collect();
    segments_match(&pat, &segs)
}

fn segments_match(pat: &[&str], segs: &[&str]) -> bool {
    match pat.split_first() {
        None => segs.is_empty(),
        Some((&"**", rest)) => (0..=segs.len()).any(|i| segments_match(rest, &segs[i..])),
        Some((first, rest)) => segs.split_first().is_some_and(|(head, tail)| {
            star_match(first.as_bytes(), head.as_bytes()) && segments_match(rest, tail)
        }),
    }
}

fn star_match(pat: &[u8], s: &[u8]) -> bool {
    match pat.split_first() {
        None => s.is_empty(),
        Some((b'*', rest)) => (0..=s.len()).any(|i| star_match(rest, &s[i..])),
        Some((c, rest)) => s
            .split_first()
            .is_some_and(|(h, t)| h == c && star_match(rest, t)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_rules_accept_legacy_drafting_settings() {
        let rules: Rules = serde_json::from_str(
            r#"{
                "testGlobs": ["**/checks/**"],
                "storeGlobs": ["**/db/**"],
                "risk": {"skimGlobs": [], "readGlobs": [], "readKeywords": []}
            }"#,
        )
        .expect("legacy rules");
        assert!(rules.is_test("src/checks/a.ts"));
        assert!(!rules.is_test("src/db/a.ts"));
    }

    #[test]
    fn globs_match_like_the_rules_expect() {
        let cases = [
            ("**/*.test.*", "packages/core/src/new.test.ts", true),
            ("**/*.test.*", "new.test.ts", true),
            ("**/__test__/**", "apps/engine/__test__/test.run.ts", true),
            ("apps/api*/**", "apps/api-v2/src/x.ts", true),
            ("apps/engine/**", "apps/engine/.env.schema", true),
            ("packages/*/src/**", "packages/core/src/a/b.ts", true),
            ("packages/*/src/**", "packages/core/test/b.ts", false),
            ("**/*.test.*", "packages/core/src/new.ts", false),
        ];
        for (pattern, path, want) in cases {
            assert_eq!(glob_match(pattern, path), want, "{pattern} vs {path}");
        }
    }

    #[test]
    fn default_rules_load_and_classify() {
        let rules = Rules::load(None).expect("built-in rules parse");
        assert!(rules.is_test("packages/core/src/x.test.ts"));
        assert!(rules.is_test("pkg/store/store_test.go"));
        assert!(rules.is_test("apps/web/src/banner.stories.tsx"));
    }
}
