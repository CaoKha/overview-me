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
- **Page** `<store>/<head>.review.md`, in the format below. `overview-me page <md>` renders it and rejects a `path:line` that points at no line or, outside flow box paths, at a single blank or punctuation-only line (at `<base>` under `### Before`, else at `<head>`), a node id the map lacks, an invalid block, or a part over its limit.

## Steps

1. **Find the change.** `overview-me base [<pr>]` prints `base`, `head`, `mode`, `pr`. Pass a PR only when the user names one; when the user gives a base and a head, use those and skip this command. `local`/`stale`: see `cli.md`.
2. **Understand it.** Read the PR description (`gh pr view <pr> --json title,body`), `<store>/codebase.md` if it exists (reuse its module names), the diff, and enough surrounding code to know how the feature is reached and what it calls.
3. **Write the map.** Use one stop per reason to change. Aim for 8–15 stops on a ~20-file PR, fewer on small ones, and module-level stops on huge ones. Edges only for a call, import, event or request you saw, with `at` citing it. Run `validate` until `ok`.
4. **Write the page** as `<root>/references/page-layout.md` says: the sentence, its picture, one input before and after, both flow diagrams (`<root>/references/flow-blocks.md`) and the walk through them (`<root>/references/explorer-blocks.md`). Leave Read order to the CLI. Every Before box must exist at `<base>`; every After box at `<head>`; every arrow is a call, import, event or request you read, with `at`. For each After box with a node that has sites and a box kind other than `removed`, at least one path must overlap a site of that node. If the flow is new, write `### Before: none` and one line instead of a Before diagram. The walk's first input is `side`; add the condition the change is about when the code tests one.
5. **Prove it.** Before rendering, re-open the code behind each arrow. Drop what you cannot confirm. Then reread the page as a newcomer (`page-layout.md`).
6. **Render** with `overview-me page <md>` and fix what it reports. Then show it as `<root>/references/show-page.md` says.
7. **Hand off:** the link (or HTML path), map and page paths, stop count and the opening sentence.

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

## In one sentence
<what the change does for its user>

```picture
<the new story, start to end, see page-layout.md>
```

## Example
```example
<one input, its result before and its result after, see page-layout.md>
```

## How it works
### Before: <how it worked at base, in a few words>
```flow
{ … boxes at base … }
```

### After: <how it works now, in a few words>
```flow
{ … boxes at head … }
```

```explorer
{ … a `side` input, and one path per combination … }
```
````

## Writing rules

- Simple technical English. State only what the code shows; cite `path:line` for every step and put node ids on changed boxes and steps.
