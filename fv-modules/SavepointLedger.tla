---- MODULE SavepointLedger ----
\* savepoint-fallback + ledger-insert: a nested ledger write is followed by a caller charge.
EXTENDS Integers, FiniteSets
CONSTANTS Amount, WriteInCallerTx
VARIABLES phase, charged, ledger
vars == <<phase, charged, ledger>>

Init == /\ phase = "nested" /\ charged = 0 /\ ledger = 0

\* The nested INSERT succeeds. An independent transaction publishes its row immediately.
Write ==
  /\ phase = "nested"
  /\ phase' = "charge"
  /\ ledger' = IF WriteInCallerTx THEN ledger ELSE Amount
  /\ UNCHANGED charged

\* The nested INSERT fails and rolls back. The fallback returns the original input.
Fallback ==
  /\ phase = "nested"
  /\ phase' = "unchanged"
  /\ UNCHANGED <<charged, ledger>>

\* The caller stages a fee after a successful nested write.
Charge ==
  /\ phase = "charge"
  /\ phase' = "commit"
  /\ UNCHANGED <<charged, ledger>>

\* Caller commit publishes any staged writes. The fallback path has none.
Commit ==
  /\ phase \in {"commit", "unchanged"}
  /\ phase' = "done"
  /\ charged' = IF phase = "commit" THEN Amount ELSE charged
  /\ ledger' = IF phase = "commit" /\ WriteInCallerTx THEN Amount ELSE ledger

\* The caller can roll back before commit.
Abort ==
  /\ phase \in {"nested", "charge", "commit", "unchanged"}
  /\ phase' = "done"
  /\ UNCHANGED <<charged, ledger>>

Next == Write \/ Fallback \/ Charge \/ Commit \/ Abort
Spec == Init /\ [][Next]_vars
TypeOK ==
  /\ phase \in {"nested", "charge", "commit", "unchanged", "done"}
  /\ charged \in {0, Amount} /\ ledger \in {0, Amount}
RowIffCharged == ledger = charged
====
