<!-- Generated from fv-promises.json. Run UPDATE_SCHEMA=1 cargo test fv::tests. -->

             # TLA+ catalogue

             `overview-me fv extract` selects modules from detections in each file group.              `overview-me fv check` writes one config per promise and includes the finite `TypeOK`              invariant in every config. Each config disables deadlock checking so a completed              model can stop. A type failure or a mutation that misses its target is a model error.

             The scanner reads committed non-test code. A detected lock or status update connects              files that share its table. A scheduled retry can also connect to code it imports.              Confirm transaction scope and guards against the cited code before interpreting a result.              A cited override can change an inferred boolean.

## SettleOnce

Select a pending row, update its status and credit its balance.

Required detections are `status-settle`.

### Actions

- `Commit`. Publish the status and, in a shared transaction, the credit.
- `Credit`. Commit the credit after the status was committed separately.
- `Fail`. Stop after the status commits and before a separate credit commits.
- `Read`. Select a pending row and optionally lock it through commit.
- `Settle`. Update the status, optionally rechecking it under the write lock.

### Constants

- `RowLock` defaults to TRUE and becomes FALSE when `unlocked-settle` is detected near `status-settle` on the same table and in the same symbol. `row-lock` provides positive evidence.
- `Rows = 2`
- `SameTx` defaults to TRUE and becomes FALSE when `separate-settle-tx` is detected near `status-settle` on the same table and in the same symbol. `same-settle-tx` provides positive evidence.
- `StatusRecheck` uses `status-settle`.
- `Workers = 2`

### Promises

- `BalanceMatchesSettled` (critical). The balance equals the total for rows that settled. A settled row can go uncredited or an amount can be credited twice.
- `SettledOnce` (critical). Each row settles at most once. The same row settles twice.

### Mutations

- `no-lock-no-recheck` sets `RowLock = FALSE`, `StatusRecheck = FALSE` and breaks `SettledOnce` with exit 12.
- `separate-tx` sets `SameTx = FALSE` and breaks `BalanceMatchesSettled` with exit 12.

### Assumptions

- Bounds as listed.
- The credit is computed from the rows the status update changed, using returning() or a CTE.
- A status recheck that skips a row also skips its credit.
- Each settled row contributes one unit to the balance.

## CutoffSweep

Check a scheduled sweep when the settlement, cutoff query and timestamp default refer to the same table.

Required detections are `status-settle`, `cutoff-query`, `created-at-now`, `cron-retry`.

### Actions

- `Begin`. Begin the writer transaction and stage an invisible row.
- `Commit`. Make the row visible and assign its timestamp if using commit time.
- `Cut`. Capture the cutoff when a scheduled attempt starts.
- `Retry`. Restart a failed attempt before settlement.
- `Select`. Read visible pending rows older than the cutoff.
- `Settle`. Settle the selected rows and complete the run.
- `Tick`. Advance the model clock.

### Constants

- `CreatedAtIsTxStart` uses `created-at-now`.
- `MaxClock = 3`
- `Retries = 1`
- `Runs = 2`
- `Txs = 2`

### Promises

- `SweepCoversCutoff` (low). Every committed row older than a completed run’s cutoff has settled. A completed sweep can leave an eligible row pending.

### Assumptions

- Bounds as listed.
- Database-side current timestamps use transaction-start time when configured.
- A retry restarts the attempt before settlement.

## RmwProgress

Read progress, write an increment within a cap and record a ledger entry.

Required detections are `rmw-progress`.

### Actions

- `Commit`. Publish the update and ledger entry together.
- `Read`. Read progress and optionally lock the row through commit.
- `Write`. Stage the computed value and ledger insert if the value fits under the cap.

### Constants

- `Cap = 1`
- `Delta = 1`
- `EnforceCap = TRUE`
- `RowLock` defaults to TRUE and becomes FALSE when `unlocked-rmw` is detected near `rmw-progress` on the same table and in the same symbol. `row-lock` provides positive evidence.
- `Workers = 2`

### Promises

- `CapHeld` (critical). Progress stays within the cap. Progress can exceed the limit.
- `ProgressMatchesLedger` (critical). Progress equals the sum of committed ledger entries. The recorded progress can undercount the committed increments.

### Mutations

- `no-lock` sets `RowLock = FALSE` and breaks `ProgressMatchesLedger` with exit 12.
- `no-cap` sets `EnforceCap = FALSE` and breaks `CapHeld` with exit 12.

### Assumptions

- Bounds as listed.
- The update and ledger insert share a transaction.
- The update enforces the cap against the computed value.

## SavepointLedger

Check the caller’s charge against a nested ledger write that can fail.

Required detections are `transactional-ledger`.

### Actions

- `Abort`. Roll back the caller’s transaction.
- `Commit`. Publish the caller’s writes.
- `Fallback`. Handle a failed insert with a savepoint fallback or abort the caller.
- `Write`. Stage the charge and nested insert, or publish the insert from an independent transaction.

### Constants

- `HasFallback` defaults to TRUE and becomes FALSE when `ledger-without-fallback` is detected. `savepoint-fallback` provides positive evidence.
- `WriteInCallerTx` defaults to TRUE and becomes FALSE when `independent-ledger` is detected near `transactional-ledger` on the same table and in the same symbol. `transactional-ledger` provides positive evidence.

### Promises

- `RowIffCharged` (critical). The ledger entry and charge appear together. A ledger entry can be committed without its charge.

### Mutations

- `outside-caller-tx` sets `WriteInCallerTx = FALSE` and breaks `RowIffCharged` with exit 12.

### Assumptions

- Bounds as listed.
- A savepoint fallback returns the original input and skips the caller’s charge. Without a fallback, a failed insert aborts the caller.
- Each successful charge and ledger insert represent the same unit amount.

## LockTimeout

Check whether a waiter terminates when two transactions contend for one lock.

Required detections are `locking-transaction`.

### Actions

- `Acquire`. The waiter acquires the row lock when it is free.
- `Commit`. The waiter commits and releases the lock.
- `Hold`. The holder takes the row lock.
- `Release`. The holder ends its transaction and releases the lock.
- `Request`. The waiter requests the row lock.
- `Stall`. The holder stalls while keeping the lock.
- `Timeout`. Abort the waiter and release its resources.

### Constants

- `HasTimeout` defaults to TRUE and becomes FALSE when `lock-without-timeout` is detected near `locking-transaction` on the same table and in the same symbol. `lock-timeout` provides positive evidence.

### Promises

- `Terminates` (low). The waiter eventually commits or aborts. A waiting transaction can remain blocked indefinitely.

### Mutations

- `no-timeout` sets `HasTimeout = FALSE` and breaks `Terminates` with exit 13.

### Assumptions

- A holder can keep the lock for longer than callers can wait. Postgres resolves lock cycles itself.
- The waiter’s steps are weakly fair. The holder can stall indefinitely.
