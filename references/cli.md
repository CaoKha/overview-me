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
| `overview-me render <map.json> [--change --scope <text>] [--fresh] [--findings]` | Validates the map, runs `flow`, and writes the overview page `<store>/<head>.review.md` with `<!-- fill: … -->` slots. Refuses to overwrite a page unless `--fresh`. With `--findings`, adds a Findings section from `<store>/<head>.findings.json`; on an existing page it writes only that section and keeps the rest. |
| `overview-me findings <map.json> <review file> [--head <sha>]` | Reads review JSON (`comments`, as pr-overview writes it) or SARIF 2.1.0 from any tool. Refuses a review of any commit but the map's head; `--head` names the commit when the file does not. Puts each finding on the node whose sites hold its lines, lists the ones outside every site, rejects those whose file, lines or quoted code are not at head, and writes `<store>/<head>.findings.json`. |
| `overview-me fv extract --base <sha> --head <sha> [--from <prev-head> \| --fresh] [--group <id>]…` | Checks for the installed `everystate`; works in `<store>/<head>.fv/`. Without `facts.json` there, writes `context.json` (each changed function of `base...head` with its hunks and `path:line` range, the changed functions it calls, its callers, and whether it is an entry point: nothing in the repo calls it) and an empty `facts.json` to fill as "The facts file" says below, and prints them. With `--from` and no facts yet, copies the previous head's facts instead, each citation moved to its line at this head. With `facts.json`, checks it against head (exits 1 with every problem), marks the statements whose lines `base...head` changed, and writes `groups.json` (each group's candidate processes and statement ids), `fv-map.json` (a drafted plan per modelled group: processes, copies, statements merged into atomic steps, dropped statements, and promises, which you declare) and, per modelled group, a TLA+ skeleton `<group>/G<n>.tla` built from the plan, with regions to fill and one region per promise. Prints `regions N (cap 40)` for each modelled group. For a group above the cap without an `oversize` reason in its plan, extract prints `too big: shrink the plan before filling <spec path>` and `fv validate` refuses the group. Rerun it after editing the facts or a plan: it keeps the fills by region id. Groups start from a process that runs a changed statement and writes or locks a table, add up to two processes that write or lock a table it uses, and are ranked by changed statements, then contended tables; the top two are modelled and `--group` adds more. Keeps filled specs unless `--fresh`; `--from` carries fills (and, for a new map, each group's promises) from a previous head and marks fills whose cited lines changed. Prints the next commands. |
| `overview-me fv validate <fv-map.json>` | Checks the facts against head, and each plan against the facts (atomic steps, no dropped lock or visible write, at least one promise, each promise an identifier with a kind, a `critical` or `low` severity and a sentence), that each spec keeps its generated skeleton, every region is filled, rechecks are used, promises are not `TRUE`, and assumptions cite lines at head. Prints `ok` or exits 1 with the problems. |
| `overview-me fv check <fv-map.json> [--group gN]...` | Writes one config per promise, plus a guards-off config for each promise that has a guard of the applicable kind (locks and rechecks for a safety promise, lock timeouts for a liveness promise), runs the installed `everystate`, and writes verdicts to `results.json` and elapsed seconds to `timings.json`. Reuses a result whose spec, config and everystate version are unchanged. `--group` checks only those groups and keeps the others' results, so a group still being filled does not block a finished one. Stops a run past 120 s or 4096 MB (`OVERVIEW_ME_FV_SECONDS`, `OVERVIEW_ME_FV_MEMORY_MB`), and kills everystate if `fv check` itself is killed. Exits 1 when a run has no verdict: it stopped at a limit (after a time limit with small state counts, raise `OVERVIEW_ME_FV_SECONDS`; after a memory limit, shrink the model; never drop the promise), or a model error (`TypeOK` fails or a run errors). It also exits 1 when a group has guards-off configs and none of them produces a valid violation, even if every run finished: the group's passes then have no verdict. Each guards-off run's own result says why: its promise still held with those guards off or it has no verdict. |
| `overview-me fv render <fv-map.json> [--fresh] [--group gN]...` | Writes `report.md` with verdicts, trace tables, citations, mutations, bounds, assumptions and prose slots. Requires current results and refuses to overwrite unless `--fresh`. `--group` reports only those groups, and its rerun command keeps them. Marks each violation **Reproduced** or **Model only** from the map's `replays` (matched by group, promise and trace id; a replay of another trace is ignored); a replay with `reproduced: false` turns the violation into a model error. Writes each violation's replay schedule to `<group>/<promise>.schedule.json` (its processes, every starting value, and every trace step with its kind, code, changed values and the step it waits for; a fail or timeout names the statement it strikes and whether the process retries; a liveness schedule adds the waiting statements with their blockers, the processes to keep paused, and the lock holders), replacing schedules of traces that no longer exist,, and prints the violations that have no replay with their trace ids and schedules. Fill the slots, then use the printed page command. |
| `overview-me snapshot` | Prints a commit holding HEAD plus every uncommitted and untracked file, without touching the branch, the index or the files. |
| `overview-me page <file.md> [--unpushed] [--theme <file.css>]…` | Writes the overview as an HTML page next to it. Each `--theme` adds a palette stylesheet to the page's palette picker (format in `DESIGN.md`); a file holding `</style` is refused. Fills ```` ```flow ```` blocks holding `@before` or `@after` from the flow file. With a `## Findings` section, shows `<store>/<head>.findings.json` on the After flow: a badge per box, and the findings in its panel. Exits 1 when a `flow` block is invalid, a slot is left, a `path:line` points at no line (for a finding, only its place is checked), a node id is not in the map, an open question cites nothing, or a Findings section has no findings file. |

## When `base` prints `local` or `stale`

- `local <sha>`: the pushed PR head differs from the local HEAD. The overview uses the pushed head: tell the user. To map the local commits instead, pass `--base <local-base> --head <local>` to `extract`.
- `stale <sha>`: the fetch of pushed PR head `<sha>` failed, and the command used local HEAD. Tell the user.

## The facts file

`fv extract` reads `<store>/<head>.fv/facts.json` (schema: `<root>/schema/fv-facts.schema.json`). You write it from the code; the CLI checks it and decides nothing about any language, framework or database.

```json
{
  "base": "<sha>", "head": "<sha>",
  "processes": [
    {
      "root": "settleJob", "path": "src/job.ts", "line": 2, "end": 2,
      "start": "job", "concurrent": true, "retries": 1,
      "statements": [
        {
          "id": "settleJob#1", "path": "src/settle.ts", "line": 5, "end": 5, "symbol": "settleCharges",
          "code": "const rows = await tx.select().from(charges).where(isPending(cutoff)).for('update')",
          "table": "charges", "operation": "read", "transaction": "settle",
          "lock": {"mode": "for update", "path": "src/settle.ts", "line": 5}
        },
        {
          "id": "settleJob#2", "path": "src/settle.ts", "line": 6, "end": 6, "symbol": "settleCharges",
          "code": "await tx.update(charges).set({ status: 'settled' }).where(eq(charges.status, 'pending'))",
          "table": "charges", "operation": "update", "transaction": "settle",
          "recheck": {"condition": "status = 'pending'", "path": "src/settle.ts", "line": 6}
        }
      ]
    }
  ],
  "transactions": [
    {"id": "settle", "path": "src/settle.ts", "line": 4, "lockTimeout": {"path": "src/settle.ts", "line": 4}}
  ],
  "timestamps": [
    {"path": "src/schema.ts", "line": 6, "table": "charges", "column": "createdAt"}
  ]
}
```

- `processes`: what runs the code. `root` is the function a run starts in, as an identifier (letters, digits, `_`), unique; `path`, `line` and `end` are its lines. `start` is `request`, `job` or `event`. `concurrent` says two runs can overlap; the draft then models two copies of a changed process. `retries` (default 0) is how many times a failed run starts again from its first statement.
- `statements`: a process's reads and writes of shared state, in the order a run executes them, through every helper it calls. `id` is `<root>#<k>`, `k` counting from 1. `path`, `line` and `end` cite the statement; `code` is exactly those lines at head (indentation and blank lines may differ); `symbol` is the function it is in. `table` is the table or other shared store; `operation` is `read`, `insert`, `update` or `delete`. Inside a transaction, an update or delete holds its table until commit.
  - `lock`: a lock the code takes explicitly (`mode` in the code's words, `skipLocked` when locked rows are skipped instead of waited for), citing one of the statement's lines. Mutations switch it off.
  - `recheck`: a `condition` the write checks again, citing one of the statement's lines. Mutations switch it off.
  - `transaction`: the id of the transaction it runs in. A helper that opens a transaction and runs twice in one process is two transactions.
- `transactions`: `id`, where it begins, and `lockTimeout`, where the code makes a lock wait give up (failing the transaction). Mutations switch it off for a liveness promise.
- `timestamps`: a column stamped with the time, where it gets it, listed only when a statement reads rows before a cutoff on it. The model then gets a clock.

The CLI rejects a file whose `base` or `head` differs from extract's, a cited line that is not at head, `code` that does not match its lines, a statement id out of order, a duplicate root or transaction id, a statement in an unknown transaction, a lock or recheck outside its statement's lines, and any unknown field. It sets `changed` itself: a statement is changed when its lines overlap a hunk of `base...head`.
