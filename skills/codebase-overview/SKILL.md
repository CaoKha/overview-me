---
name: codebase-overview
description: 'Map of the whole codebase at the default branch: modules, architecture, features and main flows. Use only when the user names this skill, for example "use codebase-overview" or /codebase-overview.'
---

# Codebase overview

A change map shows one PR. Without the rest of the system around it, the reader gets lost: they do not know what a module is for or what normally calls the changed code. The codebase overview is that context. It is written once per repo, kept up to date as main moves, and shared by every change map in the repo.

`<root>` is the overview-me plugin root: `${CLAUDE_SKILL_DIR}/../..` in Claude Code, and in other agents the folder two levels above the folder holding this SKILL.md. The steps run its CLI, `overview-me`. Read `<root>/references/cli.md` first: it says where the CLI is, what to do if it is missing, and what each command does.

The overview lives at `<store>/codebase.md`, where `<store>` is `$(dirname "$(overview-me path)")`. Like the maps, it is never committed and is shared by all worktrees.

## Steps

1. **Pick the ref.** Run `overview-me ref --file <store>/codebase.md`. Use its `ref` and `sha` as `$REF` and `$SHA`. Ask if the CLI finds no default branch.
   - Read everything at `$REF` without checking it out: `git ls-tree -r --name-only $REF`, `git show $REF:<path>`, `git grep -n <pattern> $REF`.
2. **Decide: new or update.**
   - `status current`: unless the user asked to rebuild, the overview is current. If it has every section and block the Format lists and no others, tell the user and stop. Otherwise add the missing ones, remove the ones the Format does not list, and go to step 6.
   - `status update`: use the `changed` lines and update only the sections those files touch, then bump the sha. If more than about a third of the modules changed, rebuild.
   - `status new` or `status rebuild`: build it new.
   - When updating, also add any section or block the Format lists that the file lacks, and remove any it does not list. Each Features Entry points cell must hold `name` `path:line` pairs: fill in any bare names. When updating or rebuilding, keep the feature slugs: feature-overview names its pages after them. Add or retire rows when a capability is added or removed.
3. **Survey** (new build). Breadth first. Do not read every file.
   - The README, docs index, and contributor or agent notes (`CLAUDE.md`, `AGENTS.md`, `CONTRIBUTING.md`, `docs/`).
   - The manifests and workspace files (`package.json`, `pnpm-workspace.yaml`, `Cargo.toml`, `go.mod`, `pyproject.toml`, …) for the module list, the scripts and the main dependencies.
   - The directory tree to depth 2 or 3 (`git ls-tree -d`), and file counts per top-level folder to see where the weight is.
   - Lanes: group modules by their top folders, skipping generic folders such as `src`, `apps` and `packages`. Name each lane for what that part of the system is, such as `analysis` or `storage`, and regroup modules where that makes the system clearer: at most 5 lanes in all, each 1–24 characters. Reuse these names when writing change maps for this codebase.
   - For a repo with more than about 6 modules, you may survey modules in parallel with subagents, one per module, each returning: purpose, entry points, key types, what it imports from other modules. Keep the writing to yourself.
4. **Dig** into what a reviewer needs, per module:
   - **Entry points**: routes, CLI commands, job schedules, queue consumers, UI roots, exported public APIs. Find where they are registered: the Features table cites them.
   - **Features** group the entry points behind one capability a user sees. List 3–12 features. Small repos may have fewer. Shared infrastructure stays in the lanes.
   - **Flows**: the 2–4 most common paths through the system, e.g. "a user request → api → service → db", with the real function at each hop. They become the paths of the walk.
   - **The example**: one real request and its result, from a test, the docs or a screenshot in the repo.
   - **Dependencies between modules**: who imports whom (`git grep` on import paths).
5. **Write** `<store>/codebase.md` in the format below, as `<root>/references/page-layout.md` says. Replace the example body with the full file.

   ```sh
   overview-me save codebase.md <<'EOF'
   # Codebase overview
   …
   EOF
   ```

   Read the file with any tool. To fix it, save the whole file again.
6. **Check the citations** and reread as a newcomer (`page-layout.md`) before you show the page. Open each `path:line` at `$REF` and fix any that does not point at the code it is about. Drop a claim you cannot confirm.
7. **Show the page** as `<root>/references/show-page.md` says, for `<store>/codebase.md`.
8. **Hand off.** Give the artifact link (or the HTML path), the markdown path and the opening sentence. Tell the user that Next walks through the diagram, that clicking a box lists its files to copy into their editor, that the pr-overview skill now uses it, and that feature-overview maps one feature from its Features table.

## Format

````markdown
# <Repo name> · codebase overview
<REF> · sha <SHA full> · <date> · <N> files

## In one sentence
<what a user of the system gets>

```picture
<from what a user asks for to what they get, see page-layout.md>
```

## Example
```example
<what a user asks for or does, and what they get, see page-layout.md>
```

## How it works
```flow
<modules and how they call each other, see rules>
```
```explorer
<one input whose options are the 2–4 main flows, one path each, see rules>
```

## Modules
| Module | Path | Lane | What it does | Depends on |
| --- | --- | --- | --- | --- |

## Features
| Feature | What it does | Entry points | Flow |
| --- | --- | --- | --- |
| `<kebab-case slug>` | <one user-visible capability> | `<name>` `<path:line>`, … | <the walk's option for its flow, or —> |
````

## Rules

- Use simple technical English. No marketing words.
- Every claim about code cites a repo-relative `path:line` at `$SHA`, so a reader can find it in their editor or on the forge. Lines may drift on other branches; that is fine.
- Only state what the code or docs show. Leave out what you cannot confirm.
- **Diagram**: one `flow` block, written as `<root>/references/flow-blocks.md` says for a codebase overview. One box per module that a main flow goes through, with its name from the Modules table as `sym`; group small modules to stay under the limits.
- **Walk**: one `explorer` block, written as `<root>/references/explorer-blocks.md` says. Its input asks what the user does; put the most common flow first.
- Name modules the same way everywhere: the Modules table is the vocabulary that PR overviews reuse.
- A newcomer should get the shape from the example and the walk in a few minutes. Depth belongs in the code; the overview says where to look.
- Do not write the overview into the repo, and do not edit `rules.json`. Do not suggest a `--rules` file: no skill passes one.
