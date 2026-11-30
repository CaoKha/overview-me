---
name: fv-overview
description: Model-check the concurrency design of a pushed PR with the fixed TLA+ catalogue and everystate. Use when the user asks to "model-check this PR", "can these steps race", or "check this PR for races with TLA+". Use it for explicit concurrency or model-checking requests about a PR. Plain review requests belong to the normal code review workflow.
---

# PR model check

The CLI reads the PR, detects patterns, copies fixed TLA+ modules, writes their configs, and runs
everystate. You fill the prose slots in the report. The catalogue fixes the action boundaries,
promises and severity.

`<root>` is the overview-me plugin root, two levels above this SKILL.md. Read
`<root>/references/cli.md` for the CLI setup and `<root>/skills/pr-overview/SKILL.md` for its terms and
writing rules. Use `<root>/references/fv-promises.md` to read the checks and their assumptions.

## Steps

1. **Find the pushed change.** Run `overview-me base [<PR number or link>]`. For an inferred PR, check
   its head with `gh pr view <pr> --json headRefOid`. If it differs from the CLI's head, rerun
   `overview-me base <pr>` to use the pushed head. If there is no pushed PR, ask for one and stop.
   Use the printed base and head for all citations. `<store>` is the folder from
   `dirname "$(overview-me path --head <head>)"`.
2. **Check everystate.** Run `everystate --version`. If it is missing, tell the user it installs with
   `npm install -g everystate` or `cargo install everystate`, and stop. Do not install it without asking.
3. **Extract.** Run `overview-me fv extract --base <base> --head <head>`. Read the groups, detected
   lines and required promises. Read the code at head around those lines. Compare the fixed actions
   with what can actually interleave in the PR. If the CLI missed a guard or a detection inferred a
   guard incorrectly, add a boolean constant `override` to `<store>/<head>.fv/fv-map.json` with a reason
   and a head cite (`path`, `line`, `symbol`). Rerun the same extraction without `--fresh` to regenerate
   configs from the kept map. Add assumptions with `text` and `worst` fields if needed.
   When comparing to a previous head, pass `--from <prev-head>`. Review the stale action citations
   against the new code, then extract with `--fresh` and without `--from` to make a clean draft.
   Reapply any assumptions and overrides still supported by the code.
4. **Validate.** Run `overview-me fv validate <fv-map>` until it prints `ok`. Re-extract when the
   generated files need updating. Keep the catalogue modules, configs, actions and severities as
   drafted.
5. **Check.** Run `overview-me fv check <fv-map>`. Read `results.json`. Each mutation must fail with
   its expected exit and promise. Treat a mutation mismatch, a type failure, a deadlock, a false
   checker assumption or a parse error as a model error. A counterexample in a main configuration is
   a finding about the model. Check the trace against the actual transaction boundaries and guards.
   Never weaken a property to get a pass.
6. **Render and fill.** Run `overview-me fv render <fv-map>`. Fill the `<!-- fill: … -->` slots in
   `<store>/<head>.fv/report.md`. Retell each trace in numbered steps in the code's own words and give
   the worst realistic outcome. Cite the code and explain the assumptions, including where an
   abstraction could admit a step the code blocks. Keep the verdicts and severities as rendered.
7. **Show and hand off.** Run `overview-me page <store>/<head>.fv/report.md` as
   `<root>/references/show-page.md` describes. Give the page, what was checked, the bounds and counts,
   findings with severity, assumptions and overrides, and what was left out. A pass covers all
   reachable states of the model at its bounds. Establishing that the application follows those
   steps requires evidence from the code or a recorded execution.

Optional extra promises may use `<group>/Added*.tla` and a matching `.cfg`. Add a `source: "added"`
promise per check, with the same group, module and property name as the config. Verify that a
deliberate break produces the expected counterexample and report that check. The report displays
added promises separately. Their TLA+, configs and results depend on your choices.
