---
name: feature-overview
description: 'One-page overview of one feature at the default branch, traced from its entry points through the code. Use only when the user names this skill, for example "use feature-overview" or /feature-overview.'
---

# Feature overview

Read `<root>/skills/codebase-overview/SKILL.md` first. Its ref, its store and its Rules apply, except the rules on the architecture diagram and modules: this page has one flow of stops instead.

`<root>` is the overview-me plugin root, `${CLAUDE_SKILL_DIR}/../..` in Claude Code and two folders above this SKILL.md in other agents.

## Steps

1. **Pick the ref.** Run `overview-me ref`. Use its `ref` and `sha` as `$REF` and `$SHA`.
2. **Pick the feature.** Use the slug of its row in `## Features` in `<store>/codebase.md`. If several rows match, ask, listing them. If none matches or there is no codebase overview, find the feature from the user's words and its entry points, and give it a kebab-case slug.
3. **Decide: new or update.** Run `overview-me ref --file <store>/features/<slug>.md`. Use the ref and sha it prints. Follow codebase-overview step 2 using the feature Format. When current and complete, go to step 7.
4. **Trace the feature.** Start from its entry points, checked at `$SHA`, and the row's Main flow if there is one, then follow calls through the lanes to the stores and outputs. Each stop is a function, handler or store.
5. **Write** `<store>/features/<slug>.md` in the format below. Use the feature slug in `$slug` and replace the example body with the full file.

   ```sh
   overview-me save "features/$slug.md" <<'EOF'
   # Feature overview
   …
   EOF
   ```

   Read the file with any tool. To fix it, save the whole file again.
6. **Check the gaps** as codebase-overview step 6 says.
7. **Show the page** as `<root>/references/show-page.md` says, for `<store>/features/<slug>.md`.
8. **Hand off.** Give the artifact link (or the HTML path), the markdown path and the one-paragraph summary. If there was no codebase overview, suggest `/codebase-overview`.

## Format

````markdown
# <Repo name> · <Feature> · feature overview
<REF> · sha <SHA full> · <date>

## In one paragraph
What the feature does and what the user gets.

## Entry points
- <kind: route, command, job, UI root> `<name>` → `<path:line>` (<lane>)

## Flow
```flow
<the stops on the feature's path, see rules>
```

## Walkthrough
1. <hop> `<path:line>` (<lane>)

## Path explorer
Optional: see rules.
```explorer
{ … inputs and one path per combination … }
```

## Core concepts
| Term | What it means | Defined at |
| --- | --- | --- |

## State
| Store | Reads | Writes | Defined at |
| --- | --- | --- | --- |

## Gaps
- <what you could not confirm>
````

## Rules

- Write one `flow` block as `<root>/references/flow-blocks.md` says for a feature overview. Put the numbered Walkthrough hops in the same order as the boxes.
- When the feature branches on conditions a reader would ask about, add a Path explorer over the flow's stops as `<root>/references/explorer-blocks.md` says.
- Reuse the lane names from the codebase overview. If there is no codebase overview, name the lanes as codebase-overview step 3 says.
- Keep Core concepts and State scoped to this feature.
