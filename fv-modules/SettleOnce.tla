---- MODULE SettleOnce ----
\* status-settle: select a pending row, update it and its balance, then commit.
EXTENDS Integers, FiniteSets
CONSTANTS Workers, Rows, RowLock, StatusRecheck
VARIABLES phase, picked, applies, settled, balance
W == 1..Workers
R == 1..Rows
vars == <<phase, picked, applies, settled, balance>>

Init ==
  /\ phase = [w \in W |-> "read"]
  /\ picked = [w \in W |-> 0]
  /\ applies = [w \in W |-> FALSE]
  /\ settled = [r \in R |-> 0]
  /\ balance = 0

\* FOR UPDATE locks a selected row through commit. An UPDATE also locks its row.
Held(w, r) ==
  \E v \in W \ {w}:
    /\ picked[v] = r
    /\ (RowLock /\ phase[v] \in {"settle", "commit"}) \/ (phase[v] = "commit" /\ applies[v])

\* Read the pending status and take the optional read lock.
Read(w) ==
  /\ phase[w] = "read"
  /\ \E r \in R:
       /\ settled[r] = 0
       /\ ~RowLock \/ ~Held(w, r)
       /\ picked' = [picked EXCEPT ![w] = r]
  /\ phase' = [phase EXCEPT ![w] = "settle"]
  /\ UNCHANGED <<applies, settled, balance>>

\* Stage the update and the matching unit of balance, rechecking status under the write lock.
Settle(w) ==
  /\ phase[w] = "settle"
  /\ ~Held(w, picked[w])
  /\ applies' = [applies EXCEPT ![w] = ~StatusRecheck \/ settled[picked[w]] = 0]
  /\ phase' = [phase EXCEPT ![w] = "commit"]
  /\ UNCHANGED <<picked, settled, balance>>

\* Publish both writes together and release the lock.
Commit(w) ==
  /\ phase[w] = "commit"
  /\ phase' = [phase EXCEPT ![w] = "done"]
  /\ settled' = IF applies[w] THEN [settled EXCEPT ![picked[w]] = @ + 1] ELSE settled
  /\ balance' = IF applies[w] THEN balance + 1 ELSE balance
  /\ UNCHANGED <<picked, applies>>

Next == \E w \in W: Read(w) \/ Settle(w) \/ Commit(w)
Spec == Init /\ [][Next]_vars
TypeOK ==
  /\ phase \in [W -> {"read", "settle", "commit", "done"}]
  /\ picked \in [W -> 0..Rows]
  /\ applies \in [W -> BOOLEAN]
  /\ settled \in [R -> 0..Workers]
  /\ balance \in 0..Workers
SettledOnce == \A r \in R: settled[r] <= 1
BalanceMatchesSettled == balance = Cardinality({r \in R: settled[r] > 0})
====
