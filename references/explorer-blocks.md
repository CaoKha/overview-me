# Explorer blocks

A ```` ```explorer ```` block is the walk: the page shows one step of a path at a time above the flow diagram, with Back and Next, and lights up the step's box and the arrows behind it. When the code branches, the reader picks the conditions and walks the path that choice takes. Every overview has exactly one, under `## How it works`, after its flow diagrams.

```json
{
  "inputs": [
    { "name": "side", "label": "Version", "options": { "after": "After", "before": "Before" } },
    { "name": "<input>", "label": "<what the reader picks>",
      "options": { "<key>": "<label>", "<key>": "<label>" } }
  ],
  "paths": [
    { "when": { "side": "before", "<input>": "<key>" },
      "unreachable": "<why the code never gets here>" },
    { "when": { "side": "after" }, "outcome": "<what the reader gets>",
      "steps": [
        { "box": "<flow box key>", "text": "<what this step does or decides>", "at": "<path:line>", "n": "<node id>" },
        { "box": "<flow box key>", "text": "<where the code stops>", "at": "<path:line>", "stop": true }
      ] }
  ]
}
```

## Method

1. Take the inputs from real branch conditions: the `if`, `match` or guard the code tests. Each option is a value the code treats differently, or an event that starts a different path, such as a click or a message. In a codebase overview, use one input whose options are the main flows. Keep to the one or two conditions a newcomer would ask about, such as account type, input shape, a feature flag or an error. When one path tells the story, leave `inputs` out and write one path without `when`.
2. Trace each path in the code before writing it, at the commit its diagram shows.
3. Give each step the box it runs in, one short sentence in everyday words on what it does or decides, and the `path:line` that does or decides it.
4. List the steps in the order the code runs them. The page lights the arrow from the step before; else that arrow reversed, when a call returns to its caller; else the arrow from the latest earlier step that has one. A step with none of these lights only its box: if the code does have that call, event or request, add the arrow to the flow block. Never add one only to fill the diagram.
5. End a path with `"stop": true` only where the code ends it: a refusal, an error, a hidden control. A path that runs to its end with no effect is not a stop: say so in its `outcome`. Mark a combination `unreachable` only when the code makes it impossible, and say why.
6. Share a path between combinations by leaving an input out of `when`: it then matches every option of that input.
7. The first option of each input is selected when the page opens: put the case the reader should see first.

## Fields

- **`inputs`**: optional. `name` (a short id), optional `label` (shown; defaults to the name), and `options` as `key: label`. Option keys are words, not numbers.
- **`paths`**: each has a `when` (input name → option key) and either `steps` or `unreachable`. `outcome` is an optional one-line result shown with the last step.
- **steps**: `box` is a key of the flow block the path is drawn on; `text` may name node ids, shown as chips; `at` is a `path:line` or `path:start-end`; `n` is an optional change map node id, shown as a chip; `stop` marks the last step of a dead end.

## Which diagram

- A PR overview's explorer has a `side` input with the options `before` and `after`, as its first input. The page shows only the chosen side's diagram. A path with steps names its `side` in `when` and is drawn on the last Before or After flow block above the explorer; its `at` is checked at the base or the head. When the flow is new, mark `side: before` unreachable.
- Without a `side` input, paths are drawn on the last flow block above the explorer, and checked at its commit.

## Checks

`overview-me page` fails when:

- the JSON is not valid or has an unknown field;
- the page has another `explorer` block;
- a path has more than 7 steps, or a step `text`, `outcome` or `unreachable` more than 15 words;
- an input has no options, a duplicate name, an empty label or a number as an option key, or `side` has options other than `before` and `after`;
- a `when` names an input or option that does not exist, or a path with steps in an explorer with `side` does not name its side;
- a path has both `steps` and `unreachable`, or neither; or an `outcome`, `unreachable` or step `text` is empty;
- a combination of options matches no path or more than one (the first five are listed);
- a path with steps has no flow block above it to be drawn on, or a step's box is not in that block;
- a step's `at` is not a `path:line`, points at no line, or is a single blank or punctuation-only line;
- a node id in `n`, a step's text, an `outcome` or `unreachable` is not in the map;
- a step other than the last has `stop`;
- there are more than 1000 combinations of options.
