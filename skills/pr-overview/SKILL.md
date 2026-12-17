---
name: pr-overview
description: 'One-page overview of a PR, a branch diff or uncommitted work: a change map checked against git and the flow before and after. Use only when the user names this skill, for example "use pr-overview" or /pr-overview.'
---

# PR overview

**Goal:** a developer who does not know this codebase opens one page and can review the change: what it does, how the code ran before and runs after, and what to read first.

You read the code and write the map and page text. The CLI checks your work against git and renders the page, including sections it builds from the map. Explore the way you would for any review: `git diff`, `git show <sha>:<path>`, `git grep`, `rg`, reading callers and tests.

`<root>` is the plugin root: `${CLAUDE_SKILL_DIR}/../..` in Claude Code, else two folders above this file. Read `<root>/references/cli.md` once for where the CLI is.

## The two files

- **Change map** `<store>/<head>.json`, where `<store>` is `$(dirname "$(overview-me path --head <head>)")`. JSON per `<root>/schema/change-map.schema.json`; field rules in `<root>/references/change-map.md`. Every changed line, deleted file and move belongs to exactly one **stop** (node). `overview-me validate <map>` checks it against git and prints what is missing or wrong. Iterate until it prints `ok`.
- **Page** `<store>/<head>.review.md`, in the format below. `overview-me page <md>` renders it and rejects a `path:line` that points at no line or, outside flow box paths, at a single blank or punctuation-only line (at `<base>` under `### Before`, else at `<head>`), a node id the map lacks, or an invalid `flow` block.

## Steps

1. **Find the change.** `overview-me base [<pr>]` prints `base`, `head`, `mode`, `pr`. Pass a PR only when the user names one; use the base and head the user gives if they give them. `local`/`stale`: see `cli.md`.
2. **Understand it.** Read the PR description (`gh pr view <pr> --json title,body`), `<store>/codebase.md` if it exists (reuse its module names), the diff, and enough surrounding code to know how the feature is reached and what it calls.
3. **Write the map.** Use one stop per reason to change. Aim for 8–15 stops on a ~20-file PR, fewer on small ones, and module-level stops on huge ones. Edges only for a call or import you saw, with `at` citing it. Run `validate` until `ok`.
4. **Write the page,** including both flow diagrams, as `<root>/references/flow-blocks.md` says for a PR overview. Leave Read order to the CLI. Every Before box must exist at `<base>`; every After box at `<head>`; every arrow is a call, import, event or request you read, with `at`. For each After box with a node that has sites and a box kind other than `removed`, at least one path must overlap a site of that node. If the flow is new, write `### Before: none` and one line instead of a Before diagram. When the change branches on conditions a reviewer would ask about, add a Path explorer as `<root>/references/explorer-blocks.md` says, with a `side` input.
5. **Prove it.** Before rendering, re-open the code behind each arrow. Drop what you cannot confirm.
6. **Render** with `overview-me page <md>` and fix what it reports. Then show it as `<root>/references/show-page.md` says.
7. **Hand off:** the link (or HTML path), map and page paths, stop count and the summary paragraph.

Save the map and page with these commands, using the full head sha in `$head` and replacing each example body with the full file.

```sh
overview-me save "$head.json" <<'EOF'
{ … }
EOF
overview-me save "$head.review.md" <<'EOF'
# PR overview
…
EOF
```

Read store files with any tool. To fix either file, save the whole file again.

## Uncommitted work

When `base` prints `mode uncommitted` or the user asks about work they have not committed:

- **Base** is `git rev-parse HEAD`, or the `base` that `overview-me base` prints when the user wants the branch's commits too.
- **Head** is the `head` that `overview-me snapshot` prints: a commit holding HEAD plus every staged, unstaged and untracked file. It touches no branch, index or file, and the same files give the same sha. Use its `files` count at hand-off. If it exits with `nothing uncommitted`, tell the user and stop.
- No PR description: take the intent from what the user said they are working on and the diff.
- The title says `change overview`. Run `page --unpushed`. At hand-off, say how many files were included, that nothing was committed, and, when base is HEAD, that the branch's own commits were left out.

## Format

Write these sections in the markdown. The CLI adds Read order from the map at the end.

````markdown
# <feature name> · PR overview

<base 10>...<head 10> · <n> stops

## In one paragraph
What the change does for its user and the approach the code takes, 3 to 5 sentences.

## Flow
### Before: <how it worked at base, in one line>
```flow
{ … boxes at base … }
```
1. <what this step did> `path:line` (base, N3)

### After: <how it works now, in one line>
```flow
{ … boxes at head … }
```
1. <what this step does> `path:line` (N1)

## Path explorer
Optional: see step 4.
```explorer
{ … inputs and one path per combination … }
```
````

## Writing rules

- Simple technical English. State only what the code shows; cite `path:line` for every claim and node ids for changed code.
- Small beats complete: at most ~15 arrows per flow.
