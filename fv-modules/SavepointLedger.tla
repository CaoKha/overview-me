---- MODULE SavepointLedger ----
\* transactional-ledger: a nested ledger write is followed by a caller charge.
CONSTANTS WriteInCallerTx, HasFallback
VARIABLES phase, charged, ledger
vars == <<phase, charged, ledger>>

Init == /\ phase = "nested" /\ charged = FALSE /\ ledger = FALSE

\* The nested INSERT succeeds and the caller stages the charge. An independent INSERT publishes its row immediately.
Write ==
  /\ phase = "nested"
  /\ phase' = "commit"
  /\ ledger' = IF WriteInCallerTx THEN ledger ELSE TRUE
  /\ UNCHANGED charged

\* The nested INSERT fails. A savepoint fallback rolls it back and returns the
\* original input. Without the fallback, the failure aborts the caller.
Fallback ==
  /\ phase = "nested"
  /\ phase' = IF HasFallback THEN "unchanged" ELSE "done"
  /\ UNCHANGED <<charged, ledger>>

\* Caller commit publishes any staged writes. The fallback path has none.
Commit ==
  /\ phase \in {"commit", "unchanged"}
  /\ phase' = "done"
  /\ charged' = IF phase = "commit" THEN TRUE ELSE charged
  /\ ledger' = IF phase = "commit" /\ WriteInCallerTx THEN TRUE ELSE ledger

\* The caller can roll back before commit.
Abort ==
  /\ phase \in {"nested", "commit", "unchanged"}
  /\ phase' = "done"
  /\ UNCHANGED <<charged, ledger>>

Next == Write \/ Fallback \/ Commit \/ Abort
Spec == Init /\ [][Next]_vars
TypeOK ==
  /\ phase \in {"nested", "commit", "unchanged", "done"}
  /\ charged \in BOOLEAN /\ ledger \in BOOLEAN
RowIffCharged == ledger = charged
====
