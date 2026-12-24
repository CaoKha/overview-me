//! ```` ```example ```` blocks: two or three cards that show one real input and what comes out.

use serde::Deserialize;

use crate::limits::{self, over, wordy};
use crate::page::FlowSide;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Card {
    tag: String,
    #[serde(default)]
    side: Option<Side>,
    #[serde(default)]
    code: Option<String>,
    /// A picture file in the repo.
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    alt: Option<String>,
    #[serde(default)]
    text: Option<String>,
    at: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Side {
    Before,
    After,
}

/// Problems in the example block that starts at `line`. `cite(side, span)` checks a card's
/// `path:line` at the commit of that side, and `embed(side, path)` its picture; each returns its
/// problem.
pub fn check(
    text: &str,
    line: usize,
    cite: &mut dyn FnMut(FlowSide, &str) -> Option<String>,
    embed: &mut dyn FnMut(FlowSide, &str) -> Option<String>,
) -> Vec<String> {
    let at = |msg: String| format!("example block at line {line}: {msg}");
    let cards: Vec<Card> = match serde_json::from_str(text) {
        Ok(cards) => cards,
        Err(e) => return vec![at(format!("not valid JSON ({e})"))],
    };
    let mut errs = Vec::new();
    if !(2..=3).contains(&cards.len()) {
        errs.push(at(format!("needs 2 or 3 cards, got {}", cards.len())));
    }
    for (i, card) in cards.iter().enumerate() {
        let side = match card.side {
            Some(Side::Before) => FlowSide::Before,
            Some(Side::After) => FlowSide::After,
            None => FlowSide::Neither,
        };
        let mut problems = Vec::new();
        if card.tag.trim().is_empty() {
            problems.push("\"tag\" is empty".to_owned());
        }
        problems.extend(wordy("\"tag\"", &card.tag, limits::LABEL_WORDS));
        match (&card.code, &card.image) {
            (Some(code), None) => {
                if code.trim().is_empty() {
                    problems.push("\"code\" is empty".to_owned());
                }
                let lines = code.lines().count();
                problems.extend(over("\"code\"", lines, limits::CARD_LINES, "lines"));
            }
            (None, Some(image)) => {
                if card.alt.as_deref().is_none_or(|alt| alt.trim().is_empty()) {
                    problems.push("\"image\" needs an \"alt\"".to_owned());
                }
                problems.extend(embed(side, image));
            }
            _ => problems.push("give \"code\" or \"image\", one of them".to_owned()),
        }
        if let Some(text) = &card.text {
            problems.extend(wordy("\"text\"", text, limits::CARD_WORDS));
        }
        problems.extend(cite(side, &card.at));
        errs.extend(
            problems
                .into_iter()
                .map(|p| at(format!("card {}: {p}", i + 1))),
        );
    }
    errs
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::check;
    use crate::page::FlowSide;

    fn errors(cards: &Value) -> Vec<String> {
        let side = |side: FlowSide| match side {
            FlowSide::Before => "base",
            FlowSide::After => "head",
            FlowSide::Neither => "sha",
        };
        check(
            &cards.to_string(),
            3,
            &mut |s, span| (span == "bad.rs:1").then(|| format!("{span} at {}", side(s))),
            &mut |s, path| (path == "bad.png").then(|| format!("{path} at {}", side(s))),
        )
        .into_iter()
        .map(|e| e.trim_start_matches("example block at line 3: ").to_owned())
        .collect()
    }

    #[test]
    fn an_input_and_its_results_are_accepted() {
        let cards = json!([
            { "tag": "You have", "code": "a\nb", "at": "a.rs:1" },
            { "tag": "Before", "side": "before", "code": "accepted", "text": "Nothing shows.", "at": "a.rs:1" },
            { "tag": "After", "side": "after", "image": "a.png", "alt": "The page", "at": "a.rs:1" }
        ]);
        assert_eq!(errors(&cards), Vec::<String>::new());
    }

    #[test]
    fn example_problems() {
        let long = "word ".repeat(13);
        assert_eq!(
            errors(&json!([
                { "tag": "one two three four five six", "side": "before", "code": "1\n2\n3\n4\n5\n6", "text": long, "at": "bad.rs:1" },
                { "tag": " ", "side": "after", "image": "bad.png", "at": "a.rs:1" },
                { "tag": "Both", "code": "a", "image": "a.png", "alt": "A", "at": "a.rs:1" },
                { "tag": "Neither", "at": "bad.rs:1" }
            ])),
            [
                "needs 2 or 3 cards, got 4",
                "card 1: \"tag\" has 6 words, the limit is 5",
                "card 1: \"code\" has 6 lines, the limit is 5",
                "card 1: \"text\" has 13 words, the limit is 12",
                "card 1: bad.rs:1 at base",
                "card 2: \"tag\" is empty",
                "card 2: \"image\" needs an \"alt\"",
                "card 2: bad.png at head",
                "card 3: give \"code\" or \"image\", one of them",
                "card 4: give \"code\" or \"image\", one of them",
                "card 4: bad.rs:1 at sha",
            ]
        );
        assert!(
            errors(&json!([{ "tag": "A" }]))[0].starts_with("not valid JSON (missing field `at`")
        );
    }
}
