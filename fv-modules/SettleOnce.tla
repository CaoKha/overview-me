---- MODULE SettleOnce ----
\* status-settle: select a pending row, update it and its balance, then commit.
EXTENDS Integers, FiniteSets
CONSTANTS Workers, Rows, RowLock, StatusRecheck, SameTx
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

\* Stage the status update, rechecking status under the write lock.
Settle(w) ==
  /\ phase[w] = "settle"
  /\ ~Held(w, picked[w])
  /\ applies' = [applies EXCEPT ![w] = ~StatusRecheck \/ settled[picked[w]] = 0]
  /\ phase' = [phase EXCEPT ![w] = "commit"]
  /\ UNCHANGED <<picked, settled, balance>>

\* Publish the status and release the lock. A shared transaction publishes both writes.
Commit(w) ==
  /\ phase[w] = "commit"
  /\ phase' = [phase EXCEPT ![w] = IF applies[w] /\ ~SameTx THEN "credit" ELSE "done"]
  /\ settled' = IF applies[w] THEN [settled EXCEPT ![picked[w]] = @ + 1] ELSE settled
  /\ balance' = IF applies[w] /\ SameTx THEN balance + 1 ELSE balance
  /\ UNCHANGED <<picked, applies>>

\* A separate transaction commits the credit after the status is already visible.
Credit(w) ==
  /\ phase[w] = "credit"
  /\ phase' = [phase EXCEPT ![w] = "done"]
  /\ balance' = balance + 1
  /\ UNCHANGED <<picked, applies, settled>>

\* A failure after the first commit leaves the status visible without the credit.
Fail(w) ==
  /\ phase[w] = "credit"
  /\ phase' = [phase EXCEPT ![w] = "done"]
  /\ UNCHANGED <<picked, applies, settled, balance>>

Next == \E w \in W: Read(w) \/ Settle(w) \/ Commit(w) \/ Credit(w) \/ Fail(w)
Spec == Init /\ [][Next]_vars
TypeOK ==
  /\ phase \in [W -> {"read", "settle", "commit", "credit", "done"}]
  /\ picked \in [W -> 0..Rows]
  /\ applies \in [W -> BOOLEAN]
  /\ settled \in [R -> 0..Workers]
  /\ balance \in 0..Workers
SettledOnce == \A r \in R: settled[r] <= 1
BalanceMatchesSettled == balance = Cardinality({r \in R: settled[r] > 0})
====
