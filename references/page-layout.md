# Page layout

A newcomer reads little of a long page and learns more from a picture and one real case than from text. So every overview has the same four parts, in this order, and the CLI refuses a page that says more than the limits below (`page` checks the page, `validate` the map's captions).

1. **`## In one sentence`**: what the user of the software gets. Use everyday words: no code, path, symbol or node id. A PR overview may add a second sentence when the PR makes a second, separate change.
2. **`## Example`**: one real case, as an `example` block.
3. **`## How it works`**: the flow diagram (`flow-blocks.md`) and the walk through it (`explorer-blocks.md`). Add no other text: the steps of the walk are the text.
4. **Look up**: the tables and lists the skill's Format names. They start closed on the page.

## Example blocks

```example
[
  { "tag": "<what goes in>", "code": "<the input>", "text": "<optional: one short line>", "at": "<path:line>" },
  { "tag": "Before", "side": "before", "code": "<what came out>", "at": "<path:line>" },
  { "tag": "After", "side": "after", "code": "<what comes out>", "at": "<path:line>" }
]
```

- Pick the case that shows the point best, not the most complete one. Take its values from a test, a doc or a screenshot in the repo. Do not make up values.
- Give the input first, then the result. In a PR overview, give one input and its result before and after.
- `code` is what a person would see: a command, a file, a message. Use `image` in its place to show a picture file in the repo (`png`, `jpg`, `gif`, `webp` or `svg`, at most 2 MiB on the page in all), with `alt` saying what it shows.
- `at` is the test, doc or code line the values come from. `side` is only for a PR overview: it colors the card and reads `at` and `image` at the base (`before`) or the head (`after`). Without it, they are read at the commit the page describes.

## Limits

| Part | At most |
| --- | --- |
| Opening sentence | 25 words; 30 in a PR overview |
| Example | 2 or 3 cards; per card, 5 words of tag, 12 words of text, 5 lines of code |
| Diagram | 9 boxes, 10 arrows, 5 words per box label, 3 words per arrow label |
| Walk | 7 steps per path; 15 words per step, `outcome` or `unreachable` |
| Read order | 120 characters per map caption |

Over a limit, leave out what the reader can do without: merge boxes, drop a side path, cut a clause. Do not shorten words or split one step into two.

## Reread as a newcomer

Before you render, read the sentence, the example, the box labels and the steps as someone who has never seen this repo. Replace each word that only this repo uses with an everyday one, or say what it means. Keep the repo's own names in `sym` and in the look-up parts.
