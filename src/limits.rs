//! How much a page may say. A newcomer reads little of a long page, and a model does not keep to a
//! length it is only asked for, so `page` and `validate` refuse what is over.

/// `## In one sentence`.
pub(crate) const SENTENCE_WORDS: usize = 25;
/// The same in a PR overview, which may need a second sentence for a second, separate change.
pub(crate) const PR_SENTENCE_WORDS: usize = 30;
/// Scenes in the picture under the opening sentence.
pub(crate) const SCENES: std::ops::RangeInclusive<usize> = 3..=5;
pub(crate) const SCENE_WORDS: usize = 6;
pub(crate) const BOXES: usize = 9;
pub(crate) const ARROWS: usize = 10;
/// A flow box's label, or an example card's tag.
pub(crate) const LABEL_WORDS: usize = 5;
pub(crate) const ARROW_WORDS: usize = 3;
/// Steps on one path of a walk.
pub(crate) const STEPS: usize = 7;
/// A step, or what a path ends in.
pub(crate) const STEP_WORDS: usize = 15;
pub(crate) const CARD_WORDS: usize = 12;
pub(crate) const CARD_LINES: usize = 5;
/// A map caption, in characters: it is one line of Read order.
pub(crate) const CAPTION_CHARS: usize = 120;

/// The problem when `text` has more than `max` words.
pub(crate) fn wordy(what: &str, text: &str, max: usize) -> Option<String> {
    over(what, text.split_whitespace().count(), max, "words")
}

/// The problem when `n` is over `max`.
pub(crate) fn over(what: &str, n: usize, max: usize, unit: &str) -> Option<String> {
    (n > max).then(|| format!("{what} has {n} {unit}, the limit is {max}"))
}
