---- MODULE LockTimeout ----
\* lock-timeout: two transactions request two locks in opposite order.
EXTENDS Integers, FiniteSets
CONSTANTS HasTimeout, Txs
VARIABLE phase
T == 1..Txs
vars == <<phase>>
Other(t) == Txs + 1 - t

Init == phase = [t \in T |-> "first"]

\* Acquire the first lock unless the other transaction already holds it as its second.
First(t) ==
  /\ phase[t] = "first" /\ phase[Other(t)] # "commit"
  /\ phase' = [phase EXCEPT ![t] = "second"]

\* Acquire the second lock unless the other transaction is holding it.
Second(t) ==
  /\ phase[t] = "second" /\ phase[Other(t)] \notin {"second", "commit"}
  /\ phase' = [phase EXCEPT ![t] = "commit"]

\* A waiting transaction can time out, abort and release all its locks.
Timeout(t) ==
  /\ HasTimeout
  /\ (phase[t] = "first" /\ phase[Other(t)] = "commit")
     \/ (phase[t] = "second" /\ phase[Other(t)] \in {"second", "commit"})
  /\ phase' = [phase EXCEPT ![t] = "done"]

\* Successful commit releases the locks.
Commit(t) ==
  /\ phase[t] = "commit"
  /\ phase' = [phase EXCEPT ![t] = "done"]

Step(t) == First(t) \/ Second(t) \/ Timeout(t) \/ Commit(t)
Next == \E t \in T: Step(t)
Spec == Init /\ [][Next]_vars /\ (\A t \in T: WF_vars(Step(t)))
TypeOK == phase \in [T -> {"first", "second", "commit", "done"}]
Terminates == <>(\A t \in T: phase[t] = "done")
====
