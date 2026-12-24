# Flow blocks

Every diagram in an overview is a ```` ```flow ```` block holding JSON that you write. The page draws it as lanes stacked top to bottom, boxes in each lane, and curved arrows. Hovering or tabbing to a box highlights its arrows and the boxes at their other ends, so keep the graph honest and small enough to trace. `overview-me page` checks every block and lists what is wrong.

```json
{
  "nodes": {
    "<KEY A>": { "label": "<what it does>", "sym": "<symbol>", "n": "<node id>", "kind": "added",
                 "note": "<one-line summary>", "paths": ["<path:start-end>"] },
    "<KEY B>": { "label": "<what it does>", "sym": "<symbol>", "kind": "existing", "paths": ["<path:line>"] },
    "<KEY C>": { "label": "<table, cache or queue>", "kind": "existing store", "paths": ["<path:line>"] }
  },
  "tiers": [
    [{ "name": "<lane>", "ids": ["<KEY A>"] }],
    [{ "name": "<lane>", "ids": ["<KEY B>"] }],
    [{ "name": "<lane>", "ids": ["<KEY C>"] }]
  ],
  "edges": [
    ["<KEY A>", "<KEY B>", "<label>", "added", ["<path:line>"]],
    ["<KEY B>", "<KEY C>", "<label>", null, ["<path:line>"]]
  ]
}
```

## Fields

- **`nodes`**: one box per key. The key is a short id used only inside the block.
  - `label`: what the box does, in everyday words, such as `Check the password`. At most 5 words, no symbols or paths. Required.
  - `sym`: the symbol or module name, drawn small under the label, so a reader can find it in the code.
  - `n`: the change map node id of changed code, shown as a chip.
  - `kind`: space separated. `existing` (unchanged, dashed), `added` (new, green), `removed` (deleted, red and struck through), plus `store` for tables, caches and queues (rounded). No kind means changed code (solid), in the Before and the After diagram.
  - `paths`: the files a reader opens for the box, as repo-relative `path:line`, `path:start-end` or `folder/` strings, main one first. Clicking the box lists them with copy buttons, so a developer can paste them into their editor's file search. Give every box its paths. Someone or something outside the repo has no box: name it in a step of the walk.
  - `note`: an optional one-line summary shown with the paths.
- **`tiers`**: rows, top to bottom, callers above the code they call. A lane `name` is a short name for a part of the system. Use the map's lane names in a PR overview. A row is a list of lanes `{ "name", "ids", "groups"?, "note"?, "flex"? }` side by side. `flex` is an optional CSS flex value, such as `"2"`, that makes one lane of a shared row wider. Put a box in a row below the one that calls it, and give the lane the same name again when both are in one part of the system: boxes that call each other inside one row leave no room for their arrows and labels. Put two lanes in a row only when two separate surfaces sit at the same level, such as two pages that start the flow. Every box sits in exactly one lane.
  - `groups`: optional `{ "name", "ids" }` entries that draw labelled groups inside the lane. Each group's `ids` must come from the lane's `ids`, and each id may appear in at most one group.
- **`edges`**: `[from, to, label?, style?, at?]`. The label says in at most 3 words what passes, what decides, or which transport carries it. `style` is `added` (new arrow, green), `removed` (arrow that goes away, red dashed) or `dashed` (async, fallback, cache or optional); `null` for a plain arrow. `at` lists the references behind the arrow as `path:line` (at base in a Before diagram); give it on every arrow you draw in a PR overview. Hovering the arrow shows them, and a clicked box lists them for its arrows.

## By overview

| | PR or change overview | Codebase or feature overview |
| --- | --- | --- |
| A box is | one piece of code in the flow | codebase: one module, or a few small ones grouped; feature: one stop on its path (function, handler or store) |
| `kind` | `existing`, `added`, `removed`, each with or without `store` | `store` only |
| `n` | on changed code, in both diagrams | never |
| `paths` | for changed code, the node's sites; in Before, at the base | codebase: the module's folder, then its entry points; feature: the stop's site, `path:start-end` |
| Boxes | at most 9; aim for 4 per lane | at most 9; aim for 4 per lane |
| Edges | in runtime order, at most 10 | at most 10; codebase: imports or runtime calls between modules; feature: in runtime order |
| Edge `style` | `added`, `removed`, `dashed` | `dashed` only |

`overview-me page` refuses a diagram over the limits: merge boxes that do one job for the reader, and leave out side paths.
