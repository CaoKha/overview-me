---
name: fv-overview
description: 'Model-check a pushed PR''s concurrency (transactions, locks, retries, jobs) with TLA+ and everystate, and report each race as a trace. Use for "model-check this PR", "can these steps race in this PR", "check this PR for races", or another explicit concurrency check of a PR (deadlocks, lost updates). Not for plain PR reviews, or for designs and code outside a PR.'
---

# PR model check

A model checker tries every order of the steps in a small model of the code. This skill asks
whether the steps a PR adds or changes can run in an order that breaks a promise: a row settled
twice, a lost update, a row a cutoff misses, a transaction that waits forever.

The CLI does the mechanical work, so two runs on the same commits check the same model. From git
and the code it finds the processes that run the changed statements and the processes that write
the same tables, and writes a TLA+ skeleton per group:

- one action per SQL statement, in code order, with its `path:line`;
- transaction begin, commit and failure (rollback, then retry where the code retries);
- locks (`FOR UPDATE`), status rechecks and lock timeouts as guard constants;
- bounds (two copies of the changed process, one of each partner);
- the promises the code calls for, and one config per promise plus a guards-off mutation.

You first shape the model in a plan (which processes, which statements merge into one step, which
statements to drop), and the CLI checks each choice against the code. You then fill only the regions between `\* fill <id>:` and `\* end <id>` lines: the state, the effect of
each statement, what a failure undoes, and each promise's formula. You then fill the report's
prose slots.

`<root>` is the overview-me plugin root, two levels above this SKILL.md. Read
`<root>/references/cli.md` for CLI setup, `<root>/skills/pr-overview/SKILL.md` for the writing rules,
and `<root>/references/fv-promises.md` for the promise kinds.

## Terms

- **promise**: one property a model checks, such as `SettledAtMostOnce`. A safety promise says a
  bad state never happens. The liveness promise `Terminates` says a waiting transaction stops
  waiting. A liveness check is much slower per state than a safety check.
- **plan**: the map's choice per group of processes, copies, steps, dropped statements and
  promises. You choose the promises once, in step 3. After the first `fv check`, the promise list
  is frozen.
- **replay**: a test or script that drives the real code through a violation's trace, one step
  per numbered step. A violation is **reproduced** when the real code breaks the promise the same
  way, and **model only** until a replay runs.
- **verdict**: the result of one promise: holds or violated. **holds** means no violation in
  this model at its bounds; it is a claim about the model, and it covers the code only as far as
  the fills match the code. Every promise in the plan must end with a verdict. A model error or a
  run stopped at a limit is not a verdict: it is a problem to fix before you report.
- **bounds**: the size of the model: copies per process, steps, rows and value domains. The
  draft's copies are the minimum the CLI allows. Each copy above the draft multiplies the state
  count.
- **limit**: `fv check` stops a run past `OVERVIEW_ME_FV_SECONDS` (default 120) or
  `OVERVIEW_ME_FV_MEMORY_MB` (default 4096) and prints which one it hit.

## Steps

1. **Find the pushed change.** Run `overview-me base [<PR number or link>]`. If it prints `local`,
   do as `<root>/references/cli.md` says under "When `base` prints `local` or `stale`". If it prints
   `stale`, the pushed head could not be fetched: tell the user and stop.
2. **Extract.** Run `overview-me fv extract --base <base> --head <head>`. On a new push of a PR you
   checked before, add `--from <previous head>` on the first extract only: fills carry over, and those whose code
   changed get a `stale:` line. Later extracts of the same head drop `--from`, or they reload the
   old head's fills over yours. If it reports that everystate is missing, tell the user the skill needs the
   everystate model checker, which installs with `npm install -g everystate` or
   `cargo install everystate`, and ask whether you should install it. If they say yes, run the npm
   command (or the cargo one when npm is missing), check `everystate --version`, and rerun extract.
   Otherwise stop. Never install it without that yes.
   It prints the ranked groups. The top two are modelled; add another with `--group <id>` only when
   the user asks for it or a listed group is plainly the PR's main concern.
3. **Plan the model** before filling anything. `fv-map.json` holds a drafted plan per modelled
   group, and `facts.json` lists each group's candidate processes with every statement id
   (`root#k`), its `path:line`, operation, transaction, lock and whether the PR changed it. Read the
   cited code, then edit the plan so the model is as small as the promises allow:
   - `processes`: one to three candidate roots; `copies` 2 for a process that can run twice at
     once (two requests reaching the same handler, a job whose next run or retry can start before
     the last one commits), 1 otherwise. The CLI never lets you lower the draft's copies. Each copy
     above the draft multiplies the state count, most of all for `Terminates`: add one only when a
     promise needs that process to race with itself. Swap in a candidate that writes what the promises are about if the draft
     picked a weaker partner.
   - `steps`: statement ids per step, one step per atomic action. The draft already merges what
     the code makes atomic; merge less only if a promise depends on an interleaving inside it.
   - `dropped`: a map from statement id to a one-line reason, for statements that cannot affect
     the promises: `"dropped": {"job#3": "reads a config row no modelled process writes"}`.
   - `promises`: the suggested ones that matter for this PR. This is the only step that chooses
     them, and each one you keep must end with a verdict.

   Extract caps each group at 40 regions to fill. Over the cap, it says so: shrink the plan
   (drop statements the promises do not read, merge steps the code makes atomic) and rerun extract
   before filling. If the promises need the larger model, set `"oversize"` in the plan to a one-line
   reason; the report shows it. Never drop a promise to fit.

   Rerun `fv extract` (without `--from`): it validates the plan, prints any problem, and writes the
   skeleton from it. `fv validate` rejects a step that is not atomic in the code (statements not
   consecutive, spanning a commit, a lock after its first statement, or a read without a lock
   before its end), a dropped lock or a dropped write another modelled process can see, and a
   promise whose facts the plan dropped.
4. **Fill each spec** printed by extract. Read the cited code first. Never edit outside a region.
   When you can start sub-agents, fill each group in its own, giving it this step and the group's
   spec path, or fill groups one at a time if you cannot start sub-agents.
   - `state`: `VARIABLES` for the rows and values the statements read and write, named after the
     code's tables and columns, then `StateVars`, `StateInit` and `StateTypeOK`. Keep domains small
     and finite (one or two rows, values up to 3).
   - Each statement: its effect as primed variables, `UNCHANGED` for the rest. Postgres runs READ
     COMMITTED: a write inside a transaction is visible to others only at its commit, so stage it
     per process and publish it in the commit region. A statement whose guard is a recheck
     (`Recheck_*`) must apply its status condition only when that constant is TRUE.
   - `<process>_undo`: discard what the open transaction staged.
   - Each promise: a formula over your variables, following its hint. Never `TRUE`.
   - Optional extra promises go in the `added` region, each after a line
     `\* promise Name (critical|low): one sentence`.
   - If you can consult an advisor model (a second model your coding agent offers for advice), give
     it each spec and the code each filled region cites, and ask it to find fills that do not match
     the code: an effect that writes less or more than the statement, a write staged outside its
     transaction, a guard the fill ignores, a promise formula weaker than its hint. Fix what it
     finds. Without an advisor, skip this.
5. **Validate and check.** Run the printed `fv validate` until it prints `ok`, then `fv check`.
   A model error means the model is wrong, not the code: a promise that fails `TypeOK`, or a group
   whose guards-off mutations all pass (the effects ignore the guards). Fix the fills, not the
   promise. Never weaken a promise to get a pass.

   **A run stopped at a limit has no verdict yet. Get one; never drop the promise.** Read which
   limit `fv check` hit and the state counts of the group's other runs:
   - **Time limit, small state count** (the group's other runs finished under about 100,000
     distinct states): the model is fine and the run needs more time. This is normal for
     `Terminates`. Rerun with a larger `OVERVIEW_ME_FV_SECONDS`, for example 900, and the same
     memory cap.
   - **Memory limit, or a large state count:** make the model smaller, in this order: copies back to
     the draft, drop statements the promises do not read, merge steps the code makes atomic,
     smaller domains (one or two rows, values up to 3). A plan change (copies, drops, steps)
     changes the skeleton: rerun `fv extract` without `--from`, refill the regions it reports, then
     `fv validate` and `fv check` with the same promises.

   Never remove a promise from the plan to make `fv check` finish. Never report a stopped run as
   checked. If a promise still has no verdict after both, keep it in the plan and report it as
   **no verdict**, with the bounds and limits you tried.

   **Cap memory on every everystate run.** A model checker can fill the machine's memory in
   seconds. Before each `fv check`, read the free memory (`free -m` on Linux, `vm_stat` on macOS)
   and set `OVERVIEW_ME_FV_MEMORY_MB` to at most half of it, for example
   `OVERVIEW_ME_FV_MEMORY_MB=3000 overview-me fv check <map>`; `fv check` stops a run past that cap.
   Run everystate only through `fv check`, never directly.
6. **Render.** Run the printed `fv render`. When one group is finished and another is still being
   filled, `fv check --group gN` and `fv render --group gN` handle the finished one alone; rerun
   them with the same flags. It prints each violation that has no replay yet, with its trace id
   and its replay schedule, `<group>/<promise>.schedule.json`.
7. **Replay each violation** in the real code before you fill anything. A model can be wrong, so a
   violation is only a model's claim until the code breaks the same way.
   - Work in a scratch worktree of the head (`git worktree add <dir> <head>`), never in the user's
     checkout. Commit nothing, and keep the worktree for the user.
   - Write a test or script with the repo's own test setup that follows the schedule. It lists
     each process copy, the starting values, and every step in order with its `kind` (begin,
     statement, commit, fail, timeout, tick), the `code` it runs and the values it changes. Run
     each process copy on its own connection. A step with `waitFor` starts only after that step
     finished: put a pause point there (a barrier, a second connection that waits, an advisory
     lock). Make a `fail` step's transaction error at its `code`, and a `timeout` step's lock wait
     give up there; its `outcome` says whether the process retries from the start or stops. A
     `tick` moves the clock. After step `breaksAt`, check the promise.
   - A liveness schedule (`loopsTo`) ends with processes stuck. `pending` lists each process
     waiting for a lock, at the statement that waits, and `blockedBy` who holds it; `paused` lists
     unfinished processes that must stay where they are, so the holders keep their locks (never
     let them commit). Start each pending statement, confirm it waits on a lock (for Postgres,
     `pg_locks` or `pg_stat_activity.wait_event`), and check whether the wait ends while the
     holders stay paused. It is reproduced if the wait never ends.
   - Record each run in the map's `replays` with the trace id `fv render` printed, one entry per
     trace, then rerun `fv render --fresh`. A replay of an older trace is ignored.
     `{"group": "g1", "promise": "WindowCovers", "trace": "3f9c2a7b1d04", "reproduced": true, "test": "test/cutoff.test.ts:12", "command": "npm test -- cutoff"}`
   - `reproduced: false` means the code did not follow the trace: the model is wrong, and the
     report lists it as a model error. Find the step where the code diverged, fix that fill, and
     go back to step 5.
   - If the code cannot run here (no database, no test setup), record nothing. The finding stays
     **model only**; say why in the hand-off.
8. **Fill the report.** Fill the title slot with the PR's title (`gh pr view <pr> --json title`),
   or the branch name when there is no PR. For each finding, fill the story slot with one
   paragraph in the code's words that cites `path:line`, the outcome slot with the worst realistic
   outcome in this codebase, and the fix slot with a fix to consider (or why none is needed); read
   the code before proposing one, and never apply it. A slot never changes a verdict or a severity. Add an assumption to the map's `assumptions` (with a cite, and `"group": "gN"` when it concerns one group only)
   for anything your fills assume that the code does not show. When a promise holds, say it holds
   in the model, never that the code is race-free.
9. **Show and hand off.** Run the printed `overview-me page` command as
   `<root>/references/show-page.md` describes. Give the page, what was checked, the bounds and state
   counts, the verdict of every promise in the plan (and why any has none), the violations with their severity and whether each was reproduced (the replay's path, or why
   not), the assumptions, and what was not modelled. A pass
   covers the model at its bounds, not the running system.
