---
name: pr-overview
description: 'One-page overview of a PR, a branch diff or uncommitted work: a change map checked against git, the flow before and after, and what to read first. Use for "PR overview", "change map", "map this PR/diff", "explain this PR", "change overview", "map my changes", "what did I change", "overview before I commit", "show the bugs on the flow", "put the review findings on the map". It ends with a review of the change pinned on the flow. Not a code review: skip it for review, bug-hunt or approval requests unless an overview is also asked.'
---

# PR overview

Two parts. The change map says *what changed*: every changed line belongs to one captioned stop, each claim names the tests that prove it, and `overview-me validate` rejects any label that disagrees with git. The overview page says *how the feature works*: how it is triggered, what runs before and after, what data it touches, and what to read first.

The CLI does the mechanical work. It finds the base, drafts the map, draws the Before and After flows from the code, and writes the page with every section that the map and the code can give. You write only what needs judgement: the labels in the map, the text in the page's `<!-- fill: … -->` slots, and at the end a review of the change, whose findings the CLI pins on the flow.

`<root>` is the overview-me plugin root: `${CLAUDE_SKILL_DIR}/../..` in Claude Code, and in other agents the folder two levels above the folder holding this SKILL.md. The steps run its CLI, `overview-me`. Read `<root>/references/cli.md` first: it says where the CLI is, what to do if it is missing, and what each command does.

## Terms

- **base**, **head**: the two commits the change sits between. `base...head` is the diff.
- **`<store>`**: `$(dirname "$(overview-me path)")`, the folder that holds maps and pages. It is never committed and is shared by all worktrees.
- **change map** (or map): the JSON file `<store>/<head>.json` that lists the criteria and nodes of one change.
- **criterion**: one thing the change claims to do, with its status and the tests that prove it.
- **node**: one changed place in the map, with an id like `N3`. The page calls a node a **stop**.
- **site**: a range of changed lines in a node, on the head side. The first site is the main site.
- **tour**: every node id once, in reading order.
- **slot**: a `<!-- fill: <hint> -->` in the page. Replace it with the text the hint asks for.

## Steps

1. **Find the change.** Run `overview-me base [<PR number or link>]`. Pass a PR only when the user names one. It prints `base`, `head`, `mode` and, for a PR, `pr`. A PR that is not checked out is fetched, never checked out.
   - If `base` prints `local` or `stale <sha>`, do as `<root>/references/cli.md` says under "When `base` prints `local` or `stale`".
   - `mode uncommitted`, or the user asks about work they have not committed: tell the user, and follow [Uncommitted work](#uncommitted-work) instead.
   - If it fails, or the user names another base (for example the PR below a stacked PR), use the base the user gives, or ask.
2. **Draft the map.** Run `overview-me extract --base <base> --head <head> [--spec <spec file>]`. It writes the draft map to `<store>/<head>.json` and prints:
   - the codebase overview, if one exists. Read it, and use its module names and terms;
   - every draft node with its diff, and the tests in the changed test files.
   
   The draft already folds import-only hunks into their function, groups the same edit at several places, and sets the tour. If it says it kept a map for the same base, head, path and grouping, go to step 4, unless the user asked to rebuild it (`--fresh`).
   **Large PRs (>300 draft nodes):** extract automatically groups folders and prints totals instead of every diff. Tell the user a modules-only page usually takes 5–10 minutes (estimate; more for detailed criteria). Offer either `extract --path <prefix> --map <scoped.json>` for one area, or a modules-only page for the whole change. Reuse the folder groups; do not hand-write a grouping script. `--path` requires `--map`; facts go beside the custom map unless `--out` is set. Labels are kept for the same base, head, path and grouping; changed grouping settings write a new draft. Tune with `--depth N` and repeatable `--split <prefix>` (first match wins). Read a group with `overview-me node N3 --map <map>`. Captions need one sentence per group; group calls are weighted and pruned automatically. The page caps module step slots at 20 and reports the rest.
3. **Label the map** as `<root>/references/change-map.md` says: criteria and their tests, a caption for every node, lane names, callouts, and any grouping the draft missed. Take the criteria from the PR description (`gh pr view <pr> --json body`) and the spec. Run `overview-me validate <map>` until it prints `ok`.
4. **Render.** Run `overview-me render <map>`. It validates the map, draws the flows into `<store>/<head>.flow.json`, and writes `<store>/<head>.review.md`. It prints the entry points, the unchanged code that calls or is called by the change, and what it could not draw.
5. **Fill the slots** in `<store>/<head>.review.md`. Read code only where a slot needs it:
   - **Entry points:** search for each symbol's registration to find what reaches it: a route, command, job, event or UI action.
   - **Steps:** read the cited lines. Before steps cite the base: read them with `git show <base>:<path>`.
   - **Data and state:** the types, tables, columns, config keys and messages that the nodes add, change or remove.
   - **Where it plugs in:** fill the last cell of each row. Under "Affected by the change", delete a row when nothing changes for that code, for example a caller that only calls new code. Under "Used by the change", delete a row when the change does not use it, for example a sibling the changed lines only list. Delete a table and its heading when you delete its last row. If both go, write "None." under the section heading.
   
   Leave the rest of the page as rendered. Do not redraw the flows, rewrite the tables, or repeat the map in prose. To label an arrow or add a note to a box, edit `<store>/<head>.flow.json`. To remove a wrong arrow between two stops, delete its edge from the map's `edges` and run `overview-me flow <map>`. It redraws the flow file and keeps your box and arrow label edits.
6. **Check your open questions.** The questions the page already lists come from facts. Test each question you add against the code before you keep it:
   - Look for the answer: read the code it cites, `git grep -n` its symbols at `<head>` and at `<base>`, and read the tests, the PR description, the spec and the codebase overview.
   - If you find the answer, drop the question. If the answer helps the reader, put it in the section it belongs to.
   - If the question says the code looks wrong, read the cited code again with its callers and callees. Keep it only if the problem is still there, and say exactly what the code does.
   - Keep a question only when the code in this repo cannot answer it: a value set outside the repo, an intent the PR does not state, or behaviour only a run shows. Each one cites the `path:line` it is about.
7. **Check the diagrams.** Do this on every run, also when step 2 kept an earlier map or the page already exists: a reused page carries the earlier run's mistakes.
   - Each Before box names code that exists at `<base>`: look for its label in `git show <base>:<path>` for each of its paths.
   - No Before box shows After text: the name of a symbol the change adds, or the caption of the change.
   - Each After arrow between two lanes has an import or a call behind it: read the references in the edge's `at` in the map (also on the arrow in the flow file). Treat a `validate` warning about an edge as a wrong arrow until the code says otherwise.

   Fix a box in `<store>/<head>.flow.json`. Remove a wrong arrow as step 5 says.
8. **Review the change.** Review `<base>...<head>` as `<root>/references/code-review-and-quality/code-review-and-quality.md` says: its Review Process steps 1 to 4, with its five axes and checklists. Skip the mutation experiment in its step 2, and skip its step 5: the overview runs no tests.
   - Read each file's diff with `git --no-pager diff --no-ext-diff --no-textconv --no-color <base>...<head> -- <path>`, and more code with `git show <head>:<path>`. Review the code, not the map: a caption says what the change means to do, not that it does it.
   - Write the findings to the review file `<store>/<head>.review.json`. `start_line` and `end_line` are lines of the file at `<head>`. `existing_code` is those lines, copied exactly from `git show <head>:<path>`. Zero findings is valid: write an empty `comments` list.

     ```json
     {
       "source": "code-review-and-quality",
       "head": "<head>",
       "comments": [
         {
           "path": "src/fee.rs",
           "start_line": 3,
           "end_line": 3,
           "existing_code": "    base - discount(amount)",
           "content": "What is wrong, and when it happens.",
           "suggestion_code": "    (base - discount(amount)).max(0)",
           "category": "bug",
           "severity": "high"
         }
       ]
     }
     ```

     `category` is one of bug, security, performance, maintainability, test, style, documentation, other. `suggestion_code` is optional. `severity` comes from the review's label:

     | Label | `severity` |
     | --- | --- |
     | Critical | critical for data loss or security, high otherwise |
     | Required (no prefix) | medium |
     | Optional, Consider, Nit | low |
     | FYI | drop the finding |
   - Run `overview-me findings <map> <store>/<head>.review.json --head <head>`. It writes the findings file `<store>/<head>.findings.json` and prints how many findings are on stops, outside the change and rejected, and why each was rejected. A rejected finding is your own mistake: fix its lines or `existing_code` from `git show <head>:<path>`, and run it again.
   - Run `overview-me render <map> --findings`. On an existing page it writes only the Findings section.
   - Findings are not part of the map. Do not copy them into callouts, captions or criteria, and do not edit the Findings section by hand: run `overview-me render <map> --findings` again. `overview-me` checks where a finding points, not whether it is right.
9. **Show the page** as `<root>/references/show-page.md` says, for `<store>/<head>.review.md`.
10. **Hand off.** Give the artifact link (or the HTML path), the markdown, map, review and findings paths, the stop count, the one-paragraph summary, the Watch out callouts, and the gaps (missing, partial or untested criteria, and open questions). Give the count of findings by severity, the stops with critical or high findings, the findings outside the change, and the rejected ones with their reasons. Say that overview-me checked where each finding points, not whether it is right. Tell the user that clicking a box in a flow diagram lists its files to copy into their editor, and that a badge on a box counts its findings: clicking the box lists them beside the code.

## Uncommitted work

The steps above for work that is not committed yet. The change is `<base>...<head>`, where `<base>` is HEAD and `<head>` is a snapshot of the files `git status` shows: staged, unstaged and untracked (not ignored). Commits are not part of it unless the user asks for them.

1. **Find the base.** This replaces step 1.
   - By default the base is `git rev-parse HEAD`, so the page shows only uncommitted work. If there is no commit yet, say so and stop.
   - If the user asks to include the branch's commits too ("everything on this branch", "my commits and my changes"), take the `base` that `overview-me base` prints instead.
   - If `base` prints `local`, tell the user the pushed PR head differs, and use `local-base` as the base: the snapshot holds the local HEAD. If they asked for local commits alone, follow the steps above from step 2 with `extract --base <local-base> --head <local>`. If it prints `stale <sha>`, do as `<root>/references/cli.md` says.
   - Run `git status --porcelain --untracked-files=all`. If it is empty, nothing is uncommitted: say so, offer an overview of the branch's commits, and stop.
2. **Snapshot the working tree.** Run `overview-me snapshot`. It prints `<head>`, a commit that holds HEAD plus every uncommitted and untracked file. It does not touch the branch, the index or the files. The same files always give the same sha, so a second run with no new edits reuses the map.
3. **Do steps 2 to 10**, with these changes:
   - **Large changes.** Follow step 2's >300-node branch: give the time estimate and offer a scoped area or modules-only page.
   - **No PR.** Skip `gh pr view`. Uncommitted work has no message: take the criteria from a spec if the user names one, from what the user said they are working on, and from the diff.
   - **Render.** Run `overview-me render <map> --change --scope "<scope>"`, where `<scope>` is `uncommitted files`, or `branch and uncommitted files` when the base is the merge-base. In step 8, run `overview-me render <map> --findings --change --scope "<scope>"`.
   - **Code.** Read files at `<head>` with `git show <head>:<path>`; it equals the working tree. This includes step 7: check the diagrams on every run, also when the snapshot sha reused a map or page.
   - **Page.** Run `overview-me page <store>/<head>.review.md --unpushed`. The snapshot is not on the remote, so only `path:line` under Before link to the forge (at HEAD). If `git branch -r --contains HEAD` prints nothing, HEAD is not pushed either and those links will not resolve: say so at hand-off. Clicking a box still lists its files to copy.
   - **Hand off.** Also say how many files were included, and that the snapshot is not a commit on the branch: nothing was committed, staged or changed. If the base is HEAD and the branch has commits that are not on the default branch, say they were left out, and that asking to include the branch's commits puts them on the same page.

## Writing rules

- Use simple technical English. No marketing words.
- Only state what the code shows. If you could not confirm something, put it under Open questions instead of guessing.
- Cite repo-relative `path:line` for every claim about code, and node ids (`N3`) for changed code. Say "new", "changed" or "existing" when it is not obvious.
- A slot takes one phrase or sentence, except "In one paragraph" (3 to 5 sentences) and "Data and state" (a table, or "None.").
- Once the page is written from the map, do not change the map to fit the page. If the map looks wrong, fix it, validate it, and run `overview-me render <map> --fresh`.
