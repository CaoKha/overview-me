# The overview-me CLI

The skills call the plugin root `<root>`. The CLI is `<root>/bin/overview-me`, written `overview-me` in the skills. In Claude Code the plugin installs it when a session starts; in other agents it is installed the first time a skill runs, as below.

- Before the first CLI call of a run, run `bash "<root>/scripts/ensure-cli.sh"`. It returns at once when the binary matches the plugin version; otherwise it downloads the release for this machine or builds it from source.
- If it is still missing, tell the user what the script printed and stop.
- Run it from the root of the repo under review.

| Command | What it does |
| --- | --- |
| `overview-me base [<pr>]` | Prints `base`, `head`, `mode` (`pr`, `branch` or `uncommitted`) and the PR number, if any. Uses the pushed head of the named PR or the checked-out branch's PR, fetching it without a checkout. For an inferred PR with a different pushed head, prints `local <sha>` and `local-base <sha>` for the local head and its merge base. If the fetch fails, it prints `stale <pushed sha>` and uses local HEAD. With no PR, compares the branch to the default branch. |
| `overview-me path [--head <sha>]` | Prints where the map for a head commit lives. Its folder is `<store>`. |
| `overview-me extract --base <sha> [--head <sha>] [--spec <file>] [--fresh] [--group-by dir|symbol] [--depth N] [--split <prefix>] [--path <prefix>] [--map <file>]` | Writes the facts and the draft map for `base...head` (keeps a map only for matching base, head, path and grouping unless `--fresh`). Above 300 draft nodes, groups by folder (depth 2), prints totals and the biggest folders, and prunes weighted calls to two per caller, 15 total. `--split` repeats in priority order; first matching path prefix wins. `--group-by symbol` disables automatic grouping. `--path` scopes coverage and requires `--map`. Facts default to `<map-stem>.facts.json` beside a custom map; `--out <file>` overrides that. Changed grouping settings write a new draft. Below the threshold, prints each node’s diff and test declarations. |
| `overview-me node <id> [--map <file>]` | Prints the changed hunks, deletions and moves owned by one node (default map: HEAD). |
| `overview-me validate <map.json>` | Checks a map against the schema and git. Prints `ok`, or exits 1 with the problems. |
| `overview-me flow <map.json>` | Draws the Before and After flow diagrams from the code into `<store>/<head>.flow.json`, and prints entry points, unchanged callers and callees, and removed symbols still referenced. |
| `overview-me render <map.json> [--change --scope <text>] [--fresh]` | Validates the map, runs `flow`, and writes the overview page `<store>/<head>.review.md` with `<!-- fill: … -->` slots. Refuses to overwrite a page unless `--fresh`. |
| `overview-me snapshot` | Prints a commit holding HEAD plus every uncommitted and untracked file, without touching the branch, the index or the files. |
| `overview-me page <file.md> [--unpushed] [--theme <file.css>]…` | Writes the overview as an HTML page next to it. Each `--theme` adds a palette stylesheet to the page's palette picker (format in `DESIGN.md`); a file holding `</style` is refused. Fills ```` ```flow ```` blocks holding `@before` or `@after` from the flow file. Exits 1 when a `flow` block is invalid, a slot is left, a `path:line` in the text or in a flow box points at no line, a node id in the text or on a flow box is not in the map, or an open question cites no `path:line`, file, node or criterion. |

## When `base` prints `local` or `stale`

- `local <sha>`: the pushed PR head differs from the local HEAD. The overview uses the pushed head: tell the user. To map the local commits instead, pass `--base <local-base> --head <local>` to `extract`.
- `stale <sha>`: the fetch of pushed PR head `<sha>` failed, and the command used local HEAD. Tell the user.
