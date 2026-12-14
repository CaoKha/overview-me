# The overview-me CLI

The skills call the plugin root `<root>`. The CLI is `<root>/bin/overview-me`, written `overview-me` in the skills. In Claude Code the plugin installs it when a session starts; in other agents it is installed the first time a skill runs, as below.

- Before the first CLI call of a run, run `bash "<root>/scripts/ensure-cli.sh"`. It returns at once when the binary matches the plugin version; otherwise it downloads the release for this machine or builds it from source.
- If it is still missing, tell the user what the script printed and stop.
- Run it from the root of the repo under review.

| Command | What it does |
| --- | --- |
| `overview-me base [<pr>]` | Prints `base`, `head`, `mode` (`pr`, `branch` or `uncommitted`) and the PR number, if any. Uses the pushed head of the named PR or the checked-out branch's PR, fetching it without a checkout. For an inferred PR with a different pushed head, prints `local <sha>` and `local-base <sha>` for the local head and its merge base. If the fetch fails, it prints `stale <pushed sha>` and uses local HEAD. With no PR, compares the branch to the default branch. |
| `overview-me path [--head <sha>]` | Prints where the map for a head commit lives. Its folder is `<store>`. |
| `overview-me validate <map.json>` | Checks a map against the schema and git. Prints `ok`, or exits 1 with the problems. |
| `overview-me snapshot` | Prints a commit holding HEAD plus every uncommitted and untracked file, without touching the branch, the index or the files. |
| `overview-me page <file.md> [--unpushed] [--theme <file.css>]…` | Writes the overview as an HTML page next to it. Each `--theme` adds a palette stylesheet to the page's palette picker (format in `DESIGN.md`); a file holding `</style` is refused. Exits 1 when a `flow` block is invalid, a `path:line` in the text or in a flow box points at no line, a node id in the text or on a flow box is not in the map, or an open question cites no `path:line`, file, node or criterion. |

## When `base` prints `local` or `stale`

- `local <sha>`: the pushed PR head differs from the local HEAD. The overview uses the pushed head: tell the user. To map the local commits instead, use base `<local-base>` and head `<local>`.
- `stale <sha>`: the fetch of pushed PR head `<sha>` failed, and the command used local HEAD. Tell the user.
