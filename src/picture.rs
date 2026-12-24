//! ```` ```picture ```` blocks: the opening sentence as a row of icons with short captions.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::limits::{self, wordy};

/// The icons a scene can use: name to SVG shapes (Lucide, see `assets/icons.LICENSE`).
const ICONS: &str = include_str!("../assets/icons.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scene {
    icon: String,
    text: String,
    /// Colors the scene, for where the story goes wrong or right.
    #[serde(default, rename = "tone")]
    _tone: Option<Tone>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Tone {
    Bad,
    Ok,
}

/// Problems in the picture block that starts at `line`.
pub fn check(text: &str, line: usize) -> Vec<String> {
    let at = |msg: String| format!("picture block at line {line}: {msg}");
    let scenes: Vec<Scene> = match serde_json::from_str(text) {
        Ok(scenes) => scenes,
        Err(e) => return vec![at(format!("not valid JSON ({e})"))],
    };
    let icons: BTreeMap<&str, IgnoredAny> =
        serde_json::from_str(ICONS).expect("assets/icons.json maps names to SVG shapes");
    let mut errs = Vec::new();
    if !limits::SCENES.contains(&scenes.len()) {
        let (min, max) = (limits::SCENES.start(), limits::SCENES.end());
        errs.push(at(format!(
            "needs {min} to {max} scenes, got {}",
            scenes.len()
        )));
    }
    for (i, scene) in scenes.iter().enumerate() {
        let mut problems = Vec::new();
        if !icons.contains_key(scene.icon.as_str()) {
            let known: Vec<&str> = icons.keys().copied().collect();
            problems.push(format!(
                "no icon \"{}\"; use one of {}",
                scene.icon,
                known.join(", ")
            ));
        }
        if scene.text.trim().is_empty() {
            problems.push("\"text\" is empty".to_owned());
        }
        problems.extend(wordy("\"text\"", &scene.text, limits::SCENE_WORDS));
        errs.extend(
            problems
                .into_iter()
                .map(|p| at(format!("scene {}: {p}", i + 1))),
        );
    }
    errs
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{ICONS, check};

    #[test]
    fn a_row_of_known_icons_is_accepted() {
        let scenes = json!([
            { "icon": "person", "text": "You ask about a PR" },
            { "icon": "robot", "text": "The agent reads the code" },
            { "icon": "page", "text": "You get one page", "tone": "ok" }
        ]);
        assert_eq!(check(&scenes.to_string(), 3), Vec::<String>::new());
    }

    #[test]
    fn the_agent_is_told_every_icon() {
        let icons: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(ICONS).expect("valid JSON");
        let names: Vec<String> = icons.keys().map(|name| format!("`{name}`")).collect();
        let layout = include_str!("../references/page-layout.md");
        assert!(layout.contains(&format!("one of: {}.", names.join(", "))));
    }

    #[test]
    fn picture_problems() {
        let scenes = json!([
            { "icon": "dragon", "text": "one two three four five six seven" },
            { "icon": "page", "text": " " }
        ]);
        let errs = check(&scenes.to_string(), 3);
        assert_eq!(
            errs[0],
            "picture block at line 3: needs 3 to 5 scenes, got 2"
        );
        assert!(
            errs[1].starts_with(
                "picture block at line 3: scene 1: no icon \"dragon\"; use one of bell, book,"
            ),
            "{}",
            errs[1]
        );
        assert_eq!(
            errs[2..],
            [
                "picture block at line 3: scene 1: \"text\" has 7 words, the limit is 6",
                "picture block at line 3: scene 2: \"text\" is empty",
            ]
        );
    }
}
