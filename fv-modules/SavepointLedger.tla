---- MODULE SavepointLedger ----
\* savepoint-fallback + ledger-insert: a nested ledger write is followed by a caller charge.
CONSTANT WriteInCallerTx
VARIABLES phase, charged, ledger
vars == <<phase, charged, ledger>>

Init == /\ phase = "nested" /\ charged = FALSE /\ ledger = FALSE

\* The nested INSERT succeeds and the caller stages the charge. An independent INSERT publishes its row immediately.
Write ==
  /\ phase = "nested"
  /\ phase' = "commit"
  /\ ledger' = IF WriteInCallerTx THEN ledger ELSE TRUE
  /\ UNCHANGED charged

\* The nested INSERT fails and rolls back. The fallback returns the original input.
Fallback ==
  /\ phase = "nested"
  /\ phase' = "unchanged"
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
