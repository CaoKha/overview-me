---- MODULE LockTimeout ----
\* locking-transaction: one holder and one waiter contend for a single row lock.
CONSTANT HasTimeout
VARIABLES holder, waiter
vars == <<holder, waiter>>

Init == /\ holder = "ready" /\ waiter = "ready"
Held == holder \in {"holding", "stalled"}

\* The environment can begin a transaction that acquires the lock.
Hold ==
  /\ holder = "ready" /\ waiter # "acquired"
  /\ holder' = "holding"
  /\ UNCHANGED waiter

\* A holder can stall while keeping its lock. Holding and release have no fairness.
Stall ==
  /\ holder = "holding"
  /\ holder' = "stalled"
  /\ UNCHANGED waiter

Release ==
  /\ Held
  /\ holder' = "done"
  /\ UNCHANGED waiter

\* The waiter issues its locking statement, then acquires the lock when free.
Request ==
  /\ waiter = "ready"
  /\ waiter' = "waiting"
  /\ UNCHANGED holder

Acquire ==
  /\ waiter = "waiting" /\ ~Held
  /\ waiter' = "acquired"
  /\ UNCHANGED holder

\* Timeout aborts the waiter and releases its resources. The holder keeps its lock.
Timeout ==
  /\ HasTimeout /\ waiter = "waiting" /\ Held
  /\ waiter' = "aborted"
  /\ UNCHANGED holder

\* A successful waiter releases the row lock on commit.
Commit ==
  /\ waiter = "acquired"
  /\ waiter' = "committed"
  /\ UNCHANGED holder

WaiterStep == Request \/ Acquire \/ Timeout \/ Commit
Next == Hold \/ Stall \/ Release \/ WaiterStep
Spec == Init /\ [][Next]_vars /\ WF_vars(WaiterStep)
TypeOK ==
  /\ holder \in {"ready", "holding", "stalled", "done"}
  /\ waiter \in {"ready", "waiting", "acquired", "committed", "aborted"}
Terminates == <>(waiter \in {"committed", "aborted"})
====
