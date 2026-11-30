# TLA+ catalogue

`overview-me fv extract` selects modules from detections in each group of files. The CLI reads
`fv-rules.json` and `fv-promises.json` and copies the specs from `fv-modules/`. Each spec has a finite
`TypeOK` invariant. All configs disable deadlock checking so a completed model can stop. A failure
of `TypeOK` is a model error. A mutation is a model error if it misses its expected exit or promise.
Tests check the main configs and the deliberately broken configs with everystate.

The scanner looks for Postgres, Effect and Drizzle patterns in committed non-test code. Table
names and imports connect files. A pattern match suggests a model to check. Confirm transaction
scope, protected operations and guards against the cited code before interpreting the result.
A cited override can change an inferred boolean and keeps the catalogue's bounds fixed.

## SettleOnce

Triggers on `status-settle`. `Read` selects one pending row, taking a row lock if configured.
`Settle` stages a status change and a unit balance increment. `Commit` makes the writes visible
together and releases the lock. A status recheck that skips a row is assumed to skip its balance
increment too.

- Constants. `Workers = 2`, `Rows = 2`, `RowLock` from locks before the modeled updates on the same
  table in the same symbol, and `StatusRecheck` from the guarded settlement pattern.
- `SettledOnce` (critical) requires each row to settle at most once.
- `BalanceMatchesSettled` (critical) requires the balance to equal the sum of the settled rows.
- `no-lock-no-recheck` disables both guards and breaks `SettledOnce` with exit 12.

## CutoffSweep

Triggers on `status-settle`, `created-at-now` and `cron-retry`. Writers `Begin` their
transactions, `Insert` invisible rows, and `Commit` to make them visible. `Tick` advances
the clock. Each scheduled run uses `Cut` to capture a cutoff, `Select` to query visible
pending rows older than the cutoff, `Settle` to mark the selected rows, and `Done` to
record completion. `Retry` restarts a failed attempt before settlement.

- Constants. `Txs = 2`, `Runs = 2`, `MaxClock = 3`, `Retries = 1`, and
  `CreatedAtIsTxStart` from a `createdAt.defaultNow()` definition and a cutoff query.
- `SweepCoversCutoff` (low) requires each committed row older than a completed run's
  cutoff to be settled. A writer can start before the cutoff and commit after the
  selection, which produces the expected main-config violation.
- The test-only control assigns timestamps at commit. It passes with no property change.

## RmwProgress

Triggers on `rmw-progress`. `Read` fetches progress under a lock when enabled. `Write`
stages the value read plus a delta and a ledger entry for the delta if the value fits
under the cap. `Commit` publishes both writes. The model assumes the ledger insert
shares the transaction and the cap is enforced by the update.

- Constants. `Workers = 2`, `Cap = 2`, `Delta = 1`, and `RowLock` from the matched read.
- `ProgressMatchesLedger` (critical) requires progress to equal the sum of committed
  ledger entries.
- `CapHeld` (critical) requires progress to stay within the cap.
- `no-lock` disables `RowLock` and breaks `ProgressMatchesLedger` with exit 12.

## SavepointLedger

Triggers on `savepoint-fallback` and `ledger-insert`. `Write` stages the nested insert or
publishes it from an independent transaction. `Fallback` rolls back a failed write and
returns the original input. `Charge` stages the fee only after nested success, `Commit`
publishes the caller's writes, and `Abort` models a caller rollback. Verify that the
fallback and insert are on the same code path and that an error skips the charge.

- Constants. `Amount = 1` and `WriteInCallerTx` inferred from the transaction and
  fallback in the same symbol.
- `RowIffCharged` (critical) requires the same committed ledger and fee amounts in every state.
- `outside-caller-tx` disables `WriteInCallerTx` and breaks `RowIffCharged` with exit 12.

## LockTimeout

Triggers on `lock-timeout`. `First` and `Second` acquire two locks in opposite order,
the worst-case cycle assumed by the model. `Timeout` aborts a waiting transaction and
releases its locks. `Commit` releases the locks of a completed transaction. The spec
assumes weak fairness on each transaction's steps.

- Constants. `Txs = 2` and `HasTimeout` from the detected timeout.
- `Terminates` (low) requires both transactions eventually to end.
- `no-timeout` disables `HasTimeout` and breaks `Terminates` with exit 13.
