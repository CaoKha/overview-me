# The overview-me CLI

The skills call the plugin root `<root>`. The CLI is `<root>/scripts/overview-me`, written `overview-me` in the skills. It installs the CLI if needed and exits 127 if installation fails. Run it from the root of the repo under review.

| Command | What it does |
| --- | --- |
| `overview-me base [<pr>]` | Prints `base`, `head`, `mode` (`pr`, `branch` or `uncommitted`) and the PR number, if any. Uses the pushed head of the named PR or the checked-out branch's PR, fetching it without a checkout. For an inferred PR with a different pushed head, prints `local <sha>` and `local-base <sha>` for the local head and its merge base. If the fetch fails, it prints `stale <pushed sha>` and uses local HEAD. With no PR, compares the branch to the default branch. |
| `overview-me path [--head <sha>]` | Creates `<store>` and prints where the map for a head commit lives. |
| `overview-me save <name>` | Reads stdin, creates any needed store folders and prints the path it wrote. Accepts `<40-hex>.json`, `<40-hex>.review.md`, `codebase.md` and `features/<kebab-slug>.md`. |
| `overview-me ref [--file <md>]` | Fetches origin if reachable and prints the default branch as `ref <name>` and `sha <sha>`. With `--file`, compares the second-line sha and prints `status new`, `status current`, `status update` or `status rebuild`. Update and rebuild include `old <sha>` when the second line contains a valid sha. Update also lists the changed paths as `changed <path>`. |
| `overview-me validate <map.json>` | Checks a map against the schema and git. Prints `ok`, or exits 1 with the problems, then lists test, binary and generated files left out of the map. |
| `overview-me snapshot` | Prints `head <sha>` for a commit holding HEAD plus every uncommitted and untracked file and `files <n>` for the number of paths in git status. It leaves the branch, the index and the files alone. If nothing is uncommitted, it says so on stderr and exits 1. |
| `overview-me page <file.md> [--out <file.html>] [--unpushed] [--theme <file.css>]… [--open \| --serve]` | Writes the overview as an HTML page next to it, or at `--out`. `--open` opens it locally or serves it on the tailnet in SSH sessions or when the browser command fails. `--serve` serves it directly. Both print the URL when served. Each `--theme` adds a palette stylesheet to the page's palette picker (format in `DESIGN.md`); a file holding `</style` is refused. Exits 1 when a part is over its limit (`page-layout.md`), a `flow`, `picture` or `example` block is invalid, a page with an example has no text and `picture` under `## In one sentence`, a `path:line` in the text or in a flow box points at no line, a reference in the text or behind an arrow is a single line that is blank or only punctuation (such as `])`), a node id in the text or on a flow box is not in the map, or an `explorer` block fails its checks (`explorer-blocks.md`). With a PR map, it appends Read order and checks that After boxes with a node id cite a site of that node. |

## Write store files

Save the whole file through the CLI. Replace the name and the content for the file you are writing.

```sh
overview-me save codebase.md <<'EOF'
# Codebase overview
…
EOF
```

Read store files with any tool. To fix a file, save the whole file again with the same command.

## When `base` prints `local` or `stale`

- `local <sha>`: the pushed PR head differs from the local HEAD. The overview uses the pushed head: tell the user. To map the local commits instead, use base `<local-base>` and head `<local>`.
- `stale <sha>`: the fetch of pushed PR head `<sha>` failed, and the command used local HEAD. Tell the user.
