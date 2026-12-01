---
name: ocr-overview
description: 'Findings on the overview flow: review a PR, branch or uncommitted work and pin each finding on the flow box that holds its code. Use only when the user wants findings on the overview, flow or map ("show the bugs on the flow", "put the review findings on the map", "OCR overview"), or names OpenCodeReview/OCR. A plain review request is not for this skill.'
---

# OCR overview

The overview page of pr-overview, with the findings of a code review on top. You review the change yourself and write the review file. OpenCodeReview (OCR) is optional: when the user asks for it, it picks the files and the rules in its delegate mode, and you still review with your own model, so OCR makes no LLM calls. overview-me only checks where each finding points and shows it: a badge on the flow box that holds its code, the list in the box's panel with the lines highlighted, and a Findings section in the page.

`<root>` is the overview-me plugin root: `${CLAUDE_SKILL_DIR}/../..` in Claude Code, and in other agents the folder two levels above the folder holding this SKILL.md. The steps run its CLI, `overview-me`. Read `<root>/references/cli.md` first: it says where the CLI is, what to do if it is missing, and what each command does.

Read `<root>/skills/pr-overview/SKILL.md` first. Its terms and writing rules apply as written.

## Terms

- **finding**: one comment of the review: a file, lines at head, a severity (critical, high, medium, low), a category and a text.
- **review file**: `<store>/<head>.ocr.json`, the review as you wrote it.
- **findings file**: `<store>/<head>.findings.json`, written by `overview-me findings`. Each finding is on a stop, outside the change, or rejected.

## Rules

- A finding goes on a stop only when its lines are inside that node's sites. One outside every site is listed as "outside this change". One whose file, lines or quoted code are not at head is rejected. The CLI decides this, not you.
- A review of any commit other than the map's head is refused. Always review `<base>...<head>` with the same two commits as the map.
- Findings are not part of the map. Do not copy them into callouts, captions or criteria, and do not edit the Findings section by hand: run `overview-me render <map> --findings` again.
- With OCR, use only its delegate mode. Do not run `ocr review`, `ocr scan` or `ocr llm test`, even when OCR has a model provider.
- `overview-me` checks where a finding points, not whether it is right. Say so at hand-off.

## Steps

1. **Map the change.** Follow pr-overview steps 1 to 3: find the base and head, draft the map, label it, and run `overview-me validate <map>` until it prints `ok`. For uncommitted work, follow steps 1 and 2 of pr-overview's "Uncommitted work" section instead of pr-overview step 1: `<head>` is the commit `overview-me snapshot` prints. If the map for this head already validates, reuse it.
   If `base` prints `local` or `stale <sha>`, do as `<root>/references/cli.md` says under "When `base` prints `local` or `stale`".
2. **Pick the review.** By default, review the change yourself (step 3). Use OCR (step 4) only when the user names OpenCodeReview or OCR and `ocr --version` works. If they name it and `ocr` is missing, tell them it installs with `npm install -g @alibaba-group/open-code-review`, and ask whether to install it or review without it. Do not install it without a yes.
3. **Review.** Write the review file `<store>/<head>.ocr.json`.
     1. Make a checklist of every file in `git diff --name-only <base>...<head>`. Skip generated, lock and vendored files, and note the reason.
     2. For each file, read its diff with `git --no-pager diff --no-ext-diff --no-textconv --no-color <base>...<head> -- <path>`, and read more code with `git show <head>:<path>` where you need it. Review the code, not the map: a caption says what the change means to do, not that it does it. Mark each file reviewed, or skipped with the reason.
     3. Keep a finding only when the code shows the problem. Drop likely false positives. Severity: critical and high for bugs, security problems and data loss; medium for performance, error handling and maintainability; low for style and small suggestions.
     4. Write the review file as below. `start_line` and `end_line` are lines of the file at `<head>`. `existing_code` is those lines, copied exactly from `git show <head>:<path>`.

        ```json
        {
          "source": "Code review",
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

        `category` is one of bug, security, performance, maintainability, test, style, documentation, other. `suggestion_code` is optional.
4. **Review with OCR**, only as step 2 says. Do step 3 with these changes:
   - Run `ocr delegate preview --format json --from <base> --to <head>`. Its `reviewable_files` are the checklist.
   - Run `ocr delegate rule --format json --from <base> --to <head> <every reviewable path>`. It gives the rule checklist of each group of files. Review each file against its group's rules.
   - Set `"source"` to `"OpenCodeReview (delegate)"`.
5. **Place the findings.** Run `overview-me findings <map> <store>/<head>.ocr.json --head <head>`. It prints how many findings are on stops, outside the change and rejected, and why each was rejected.
   - If it says the review is of another commit, review again at `<head>`.
   - A rejected finding is your own mistake. Fix its lines or `existing_code` from `git show <head>:<path>`, then run `overview-me findings` again.
6. **Render.** Run `overview-me render <map> --findings`, with `--change --scope "<scope>"` for uncommitted work as pr-overview's "Uncommitted work" section says.
   - If the page `<store>/<head>.review.md` already exists, only its Findings section is written. The text you filled in before is kept.
   - If the page is new, fill its slots and check its questions as pr-overview steps 5 and 6 say.
   - Always do pr-overview step 7 (check the diagrams), on a new page and on an existing one.
7. **Show the page** as `<root>/references/show-page.md` says, for `<store>/<head>.review.md`. For uncommitted work, pass `--unpushed`.
8. **Hand off.** Give:
   - the artifact link (or the HTML path), and the paths of the map, the review file and the findings file;
   - the count of findings by severity, the stops with critical or high findings, and the findings outside the change;
   - the rejected findings with their reasons;
   - coverage: how many files you reviewed and skipped, with the reasons;
   - that overview-me checked where each finding points, not whether it is right;
   - that a badge on a box counts its findings (red for critical and high), and clicking the box lists them beside the code.
