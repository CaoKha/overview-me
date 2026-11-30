---
name: fv-overview
description: Model-check the concurrency design of a pushed PR with the fixed TLA+ catalogue and everystate. Use when the user asks to "model-check this PR", "can these steps race", or "check this PR for races with TLA+". Use it for explicit concurrency or model-checking requests about a PR. Plain review requests belong to the normal code review workflow.
---

# PR model check

The CLI detects patterns in the PR, generates and checks the fixed models, and renders the verdicts,
bounds, assumptions and counterexamples. You check whether the model fits the code and fill the
report's prose slots.

`<root>` is the overview-me plugin root, two levels above this SKILL.md. Read
`<root>/references/cli.md` for CLI setup, `<root>/skills/pr-overview/SKILL.md` for the writing rules,
and `<root>/references/fv-promises.md` for the catalogue.

## Steps

1. **Find the pushed change.** Run `overview-me base [<PR number or link>]`. If `base` prints
   `local`, tell the user the model uses the pushed PR head because their local HEAD differs.
   If `base` prints `stale <sha>`, tell the user the fetch of pushed PR head `<sha>` failed and the
   command used local HEAD, then stop.
   If there is no pushed PR, ask for one and stop.
2. **Extract.** Run `overview-me fv extract --base <base> --head <head>` with the printed commit IDs.
   When comparing to a previous head, pass `--from <prev-head>`. If extraction reports an everystate
   installation error, relay it and stop. Read the detected code at head and decide whether it
   supports the catalogue's transaction boundaries, actions and guards. If an inferred constant is
   wrong, edit the override in the printed map using the
   [FV map schema](../../schema/fv-map.schema.json). Use the printed constant key and supply a
   reason and a head citation. Add cited assumptions if the code calls for them. For any stale
   entry, review its evidence and update or remove the entry.
3. **Validate and check.** Run the printed commands. Fix any validation errors before checking.
   Treat checker and mutation errors as model errors. Never weaken a property to get a pass.
4. **Render and fill.** Run the printed render command. Fill each trace slot with one paragraph in
   the code's words, and each outcome slot with the concrete worst outcome in this codebase.
   Explain where the code supports or rules out the model's steps. Keep the verdicts and severities.
5. **Show and hand off.** Run the printed page command as `<root>/references/show-page.md` describes.
   Give the page, what was checked, the bounds and counts, findings with severity, assumptions and
   overrides, and what was left out. A pass covers the reachable states of the model at its bounds.
   Use code or a recorded execution to establish whether the application follows those steps.

Optional extra promises may use an `Added*` module and a matching config in a group folder printed
by extract. Register each promise in the map's `added` field. Verify that a deliberate break produces
the expected counterexample and report that check. The added results depend on the supplied model.
