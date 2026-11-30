---- MODULE RmwProgress ----
\* rmw-progress: read progress, write the increment and its ledger entry, then commit.
EXTENDS Integers, FiniteSets
CONSTANTS Workers, Cap, Delta, RowLock, EnforceCap
VARIABLES phase, seen, progress, ledger
W == 1..Workers
vars == <<phase, seen, progress, ledger>>

Init ==
  /\ phase = [w \in W |-> "read"]
  /\ seen = [w \in W |-> 0]
  /\ progress = 0 /\ ledger = {}

\* Read progress and optionally lock the row through commit.
Read(w) ==
  /\ phase[w] = "read"
  /\ ~RowLock \/ ~\E v \in W: phase[v] \in {"write", "commit"}
  /\ seen' = [seen EXCEPT ![w] = progress]
  /\ phase' = [phase EXCEPT ![w] = "write"]
  /\ UNCHANGED <<progress, ledger>>

\* Stage the update and a ledger insert if the computed progress fits under the cap.
Write(w) ==
  /\ phase[w] = "write"
  /\ ~\E v \in W: phase[v] = "commit"
  /\ phase' = [phase EXCEPT ![w] = IF ~EnforceCap \/ seen[w] + Delta <= Cap THEN "commit" ELSE "done"]
  /\ UNCHANGED <<seen, progress, ledger>>

\* Make the update and the ledger entry visible together and release the lock.
Commit(w) ==
  /\ phase[w] = "commit"
  /\ phase' = [phase EXCEPT ![w] = "done"]
  /\ progress' = seen[w] + Delta
  /\ ledger' = ledger \cup {w}
  /\ UNCHANGED seen

Next == \E w \in W: Read(w) \/ Write(w) \/ Commit(w)
Spec == Init /\ [][Next]_vars
TypeOK ==
  /\ phase \in [W -> {"read", "write", "commit", "done"}]
  /\ seen \in [W -> 0..(Workers * Delta)]
  /\ progress \in 0..(Workers * Delta) /\ ledger \subseteq W
ProgressMatchesLedger == progress = Cardinality(ledger) * Delta
CapHeld == progress <= Cap
====
