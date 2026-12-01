---
name: fv-overview
description: 'Model-check the concurrency a pushed PR adds (transactions, locks, retries, jobs) with TLA+ and everystate, and report each race as a trace. Use only when the user names this skill, for example "use fv-overview" or /fv-overview.'
---

# PR model check

A model checker tries every order of the steps in a small model of the code. This skill asks
whether the steps a PR adds or changes can run in an order that breaks a promise: a row settled
twice, a lost update, a row a cutoff misses, a transaction that waits forever.

You read the code; the CLI does the mechanical work, so two runs on the same facts check the
same model. From git the CLI lists the changed functions, their callers and entry points. You
write the facts: the processes that run the changed statements on shared state, the processes
that write the same state, and each statement's exact code. The CLI checks every fact against
the code at head, groups the processes, and writes a TLA+ skeleton per group:

- one action per step, in code order, with its `path:line`;
- transaction begin, commit and failure (rollback, then retry where the facts say so);
- locks, rechecks and lock timeouts as guard constants;
- bounds (two copies of a changed process that can overlap with itself, one of each partner);
- one config per promise you declare, plus a guards-off mutation.

You then shape the model in a plan (which processes, which statements merge into one step, which
statements to drop) and declare the promises the PR must keep; the CLI checks each choice
against the facts. You then fill only the regions between `\* fill <id>:` and `\* end <id>`
lines: the state, the effect of each step, what a failure undoes, and each promise's formula.
You then fill the report's prose slots.

`<root>` is the overview-me plugin root, two levels above this SKILL.md. Read
`<root>/references/cli.md` for CLI setup and the facts format, and
`<root>/skills/pr-overview/SKILL.md` for the writing rules.

## Terms

- **facts**: `facts.json`, your list of processes, their statements on shared state,
  transactions and clock columns, each with the code it cites. The CLI checks it against head.
- **promise**: one property a model checks, such as "a pending row is settled at most once". You
  write every promise. A **safety** promise says a bad state never happens. A **liveness**
  promise says something good eventually happens, such as a lock wait ending. A liveness check
  is much slower per state than a safety check.
- **plan**: the map's choice per group of processes, copies, steps, dropped statements and
  promises. You choose the promises once, in step 4. After the first `fv check`, the promise list
  is frozen.
- **replay**: a test or script that drives the real code through a violation's trace, one step
  per numbered step. A violation is **reproduced** when the real code breaks the promise the same
  way, and **model only** until a replay runs.
- **verdict**: the result of one promise: holds or violated. **holds** means no violation in
  this model at its bounds; it is a claim about the model, and it covers the code only as far as
  the facts and fills match the code. Every promise in the plan must end with a verdict. A model
  error or a run stopped at a limit is not a verdict: it is a problem to fix before you report.
- **bounds**: the size of the model: copies per process, steps, rows and value domains. The
  draft's copies are the minimum the CLI allows. Each copy above the draft multiplies the state
  count.
- **limit**: `fv check` stops a run past `OVERVIEW_ME_FV_SECONDS` (default 120) or
  `OVERVIEW_ME_FV_MEMORY_MB` (default 4096) and prints which one it hit.

## Steps

1. **Find the pushed change.** Run `overview-me base [<PR number or link>]`. If it prints `local`,
   do as `<root>/references/cli.md` says under "When `base` prints `local` or `stale`". If it prints
   `stale`, the pushed head could not be fetched: tell the user and stop.
2. **Read the change.** Run `overview-me fv extract --base <base> --head <head>`. If it reports
   that everystate is missing, tell the user the skill needs the everystate model checker, which
   installs with `npm install -g everystate` or `cargo install everystate`, and ask whether you
   should install it. If they say yes, run the npm command (or the cargo one when npm is
   missing), check `everystate --version`, and rerun extract. Otherwise stop. Never install it
   without that yes.
   With no facts yet, extract writes `context.json` and an empty `facts.json` and prints both.
   `context.json` lists each changed function with its hunks, the changed functions it calls,
   its callers, and whether it is an entry point (nothing in the repo calls it: a route, command,
   job, handler or exported API).
   On a new push of a PR you checked before, add `--from <previous head>` to each extract until
   it prints the specs. It carries the previous facts (their lines moved to the new head), the
   plans' promises and the fills, and marks fills whose code changed with a `stale:` line. Drop
   `--from` after that, or it reloads the old head's fills over yours.
3. **Write the facts.** Read `context.json` and the code it cites. Follow the callers up to each
   entry point, and search the repo for other code that writes or locks the same tables or
   state. Then fill `facts.json` as `<root>/references/cli.md` says under "The facts file":
   - `processes`: each entry point that runs a changed statement on shared state, and each
     process the PR did not change that writes or locks the same state. Give its root function,
     where it starts (`request`, `job` or `event`), whether two runs can overlap (`concurrent`:
     two requests to one handler, a job whose next run or retry starts before the last one
     commits), and `retries` (how many times a failed run starts again).
   - each process's `statements`: every read or write of shared state, in the order a run
     executes them, through every helper it calls. Copy each statement's lines exactly from
     `git show <head>:<path>`. Name its table, its operation (`read`, `insert`, `update`,
     `delete`), a lock the code takes, a condition the write checks again (`recheck`), and its
     transaction.
   - `transactions`: where each begins, and where the code sets a lock timeout.
   - `timestamps`: a column stamped with the time, only when a statement reads rows before a
     cutoff on it.

   Read the stack's rules into the facts. For Postgres: `SELECT … FOR UPDATE` (or an ORM's
   `.for('update')`) is a `lock`, and `SKIP LOCKED` sets `skipLocked`; an update or delete holds
   its rows until commit without a `lock` entry; a `WHERE status = 'pending'` on the write is a
   recheck; an ORM's transaction helper is a transaction, and `SET LOCAL lock_timeout` (or a
   helper that sets it) is its `lockTimeout`; a job's retry policy is `retries`; a column that
   defaults to `now()` holds the transaction's start time and is seen by others at commit. Leave
   out seed scripts, fixtures and migrations: they do not run next to the code.

   Rerun `fv extract` until it accepts the facts. It prints each problem: a cited line that is
   not at head, code that does not match its lines, an id out of order, an unknown transaction.
   Fix the facts, never the code. It then prints the ranked groups: a changed process that
   writes or locks shared state, with up to two processes that write or lock what it uses. The
   top two are modelled; add another with `--group <id>` only when the user asks for it or a
   listed group is plainly the PR's main concern.
4. **Plan the model and declare the promises** before filling anything. `fv-map.json` holds a
   drafted plan per modelled group, and `groups.json` lists each group's candidate processes with
   every statement id, its `path:line`, operation, transaction, lock and whether the PR changed
   it. Edit the plan so the model is as small as the promises allow:
   - `processes`: one to three candidate roots; `copies` 2 for a process that can run twice at
     once, 1 otherwise. The CLI never lets you lower the draft's copies. Each copy above the
     draft multiplies the state count, most of all for a liveness promise: add one only when a
     promise needs that process to race with itself. Swap in a candidate that writes what the
     promises are about if the draft picked a weaker partner.
   - `steps`: statement ids per step, one step per atomic action. The draft already merges what
     the code makes atomic; merge less only if a promise depends on an interleaving inside it.
   - `dropped`: a map from statement id to a one-line reason, for statements that cannot affect
     the promises: `"dropped": {"job#3": "reads a config row no modelled process writes"}`.
   - `promises`: the promises this PR must keep, from the PR description, its tests, the spec and
     the code. This is the only step that chooses them, and each one must end with a verdict.
     Each is `{"name": "SettledAtMostOnce", "kind": "safety", "severity": "critical", "text":
     "A pending row is settled at most once."}`: an identifier, `safety` or `liveness`,
     `critical` when breaking it loses or corrupts data or money (else `low`), and one sentence
     in the code's words. Good promises name what goes wrong in this code, for example:
     - `SettledAtMostOnce` (safety, critical): a pending row is settled at most once.
     - `BalanceMatchesSettled` (safety, critical): the committed balance equals the sum of the
       committed settled rows.
     - `NoLostUpdate` (safety, critical): an update computed from a read never overwrites a
       concurrent committed update.
     - `WindowCovers` (safety, low): when a run that read rows older than its cutoff finishes,
       every committed row older than that cutoff has been handled.
     - `Terminates` (liveness, low): a transaction waiting for a lock eventually stops waiting,
       even when the holder never commits. Declare it only when the facts have a lock timeout:
       its mutation switches the timeouts off.

   Extract caps each group at 40 regions to fill. Over the cap, it says so: shrink the plan
   (drop statements the promises do not read, merge steps the code makes atomic) and rerun extract
   before filling. If the promises need the larger model, set `"oversize"` in the plan to a one-line
   reason; the report shows it. Never drop a promise to fit.

   Rerun `fv extract` (without `--from`): it validates the plan, prints any problem, and writes the
   skeleton from it, with a region per promise. `fv validate` rejects a plan with no promise, a
   promise that is not a usable declaration, a step that is not atomic in the code (statements
   not consecutive, spanning a commit, a lock after its first statement, or a read without a
   lock before its end), and a dropped lock or a dropped write another modelled process can see.
5. **Fill each spec** printed by extract. Read the cited code first. Never edit outside a region.
   When you can start sub-agents, fill each group in its own, giving it this step and the group's
   spec path, or fill groups one at a time if you cannot start sub-agents.
   - `state`: `VARIABLES` for the rows and values the statements read and write, named after the
     code's tables and columns, then `StateVars`, `StateInit` and `StateTypeOK`. Keep domains small
     and finite (one or two rows, values up to 3).
   - Each step: its effect as primed variables, `UNCHANGED` for the rest. Under Postgres READ
     COMMITTED, a write inside a transaction is visible to others only at its commit, so stage it
     per process and publish it in the commit region. A step whose guard is a recheck
     (`Recheck_*`) must apply its recheck condition only when that constant is TRUE.
   - `<process>_undo`: discard what the open transaction staged.
   - Each promise: a formula over your variables that says its sentence. A safety promise is a
     state predicate that holds in every reachable state. A liveness promise is a temporal
     formula; for a lock wait, `\A p \in Procs: [](Waiting(p) => <>~Waiting(p))`. Never `TRUE`.
   - If you can consult an advisor model (a second model your coding agent offers for advice), give
     it each spec, the facts and the code each filled region cites, and ask it to find facts or
     fills that do not match the code: a missed statement or lock, an effect that writes less or
     more than the statement, a write staged outside its transaction, a guard the fill ignores, a
     promise formula weaker than its sentence. Fix what it finds. Without an advisor, skip this.
6. **Validate and check.** Run the printed `fv validate` until it prints `ok`, then `fv check`.
   A model error means the model is wrong, not the code: a promise that fails `TypeOK`, or a group
   whose guards-off mutations all pass (the effects ignore the guards). Fix the fills, not the
   promise. Never weaken a promise to get a pass.

   **A run stopped at a limit has no verdict yet. Get one; never drop the promise.** Read which
   limit `fv check` hit and the state counts of the group's other runs:
   - **Time limit, small state count** (the group's other runs finished under about 100,000
     distinct states): the model is fine and the run needs more time. This is normal for a
     liveness promise. Rerun with a larger `OVERVIEW_ME_FV_SECONDS`, for example 900, and the
     same memory cap.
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
7. **Render.** Run the printed `fv render`. When one group is finished and another is still being
   filled, `fv check --group gN` and `fv render --group gN` handle the finished one alone; rerun
   them with the same flags. It prints each violation that has no replay yet, with its trace id
   and its replay schedule, `<group>/<promise>.schedule.json`.
8. **Replay each violation** in the real code before you fill anything. A model can be wrong, so a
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
     go back to step 6.
   - If the code cannot run here (no database, no test setup), record nothing. The finding stays
     **model only**; say why in the hand-off.
9. **Fill the report.** Fill the title slot with the PR's title (`gh pr view <pr> --json title`),
   or the branch name when there is no PR. For each finding, fill the story slot with one
   paragraph in the code's words that cites `path:line`, the outcome slot with the worst realistic
   outcome in this codebase, and the fix slot with a fix to consider (or why none is needed); read
   the code before proposing one, and never apply it. A slot never changes a verdict or a severity. Add an assumption to the map's `assumptions` (with a cite, and `"group": "gN"` when it concerns one group only)
   for anything your fills assume that the code does not show. When a promise holds, say it holds
   in the model, never that the code is race-free.
10. **Show and hand off.** Run the printed `overview-me page` command as
   `<root>/references/show-page.md` describes. Give the page, what was checked, the bounds and state
   counts, the verdict of every promise in the plan (and why any has none), the violations with their severity and whether each was reproduced (the replay's path, or why
   not), the assumptions, and what was not modelled. A pass
   covers the model at its bounds, not the running system.
