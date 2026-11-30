---- MODULE CutoffSweep ----
\* status-settle + created-at-now + cron-retry: sweep pending rows older than a cutoff.
EXTENDS Integers, FiniteSets
CONSTANTS Txs, Runs, MaxClock, Retries, CreatedAtIsTxStart
VARIABLES phase, createdAt, clock, run, sweep, cutoff, selected, covered, attempts
T == 1..Txs
R == 1..Runs
vars == <<phase, createdAt, clock, run, sweep, cutoff, selected, covered, attempts>>

Init ==
  /\ phase = [t \in T |-> "new"]
  /\ createdAt = [t \in T |-> 0]
  /\ clock = 0
  /\ run = 1
  /\ sweep = "cut"
  /\ cutoff = [r \in R |-> 0]
  /\ selected = {}
  /\ covered = {}
  /\ attempts = 0

\* Snapshot transaction-start time for the database default.
Begin(t) ==
  /\ phase[t] = "new"
  /\ phase' = [phase EXCEPT ![t] = "begun"]
  /\ createdAt' = IF CreatedAtIsTxStart THEN [createdAt EXCEPT ![t] = clock] ELSE createdAt
  /\ UNCHANGED <<clock, run, sweep, cutoff, selected, covered, attempts>>

\* INSERT creates a row that is still invisible to the sweeper.
Insert(t) ==
  /\ phase[t] = "begun"
  /\ phase' = [phase EXCEPT ![t] = "inserted"]
  /\ UNCHANGED <<createdAt, clock, run, sweep, cutoff, selected, covered, attempts>>

\* Make the inserted row visible and assign a timestamp if using commit time.
Commit(t) ==
  /\ phase[t] = "inserted"
  /\ phase' = [phase EXCEPT ![t] = "committed"]
  /\ createdAt' = IF CreatedAtIsTxStart THEN createdAt ELSE [createdAt EXCEPT ![t] = clock]
  /\ UNCHANGED <<clock, run, sweep, cutoff, selected, covered, attempts>>

\* Advance the clock used for timestamps and cutoffs.
Tick ==
  /\ clock < MaxClock
  /\ clock' = clock + 1
  /\ UNCHANGED <<phase, createdAt, run, sweep, cutoff, selected, covered, attempts>>

\* Capture a cutoff when the scheduled job starts an attempt.
Cut ==
  /\ run \in R /\ sweep = "cut"
  /\ cutoff' = [cutoff EXCEPT ![run] = clock]
  /\ sweep' = "select"
  /\ UNCHANGED <<phase, createdAt, clock, run, selected, covered, attempts>>

\* Query visible pending rows with a timestamp strictly before the cutoff.
Select ==
  /\ sweep = "select"
  /\ selected' = {t \in T \ covered: phase[t] = "committed" /\ createdAt[t] < cutoff[run]}
  /\ sweep' = "settle"
  /\ UNCHANGED <<phase, createdAt, clock, run, cutoff, covered, attempts>>

\* Settle the selected rows.
Settle ==
  /\ sweep = "settle"
  /\ covered' = covered \cup selected
  /\ sweep' = "done"
  /\ UNCHANGED <<phase, createdAt, clock, run, cutoff, selected, attempts>>

\* Record a completed run and allow the next scheduled run.
Done ==
  /\ sweep = "done"
  /\ run' = run + 1 /\ sweep' = "cut" /\ selected' = {} /\ attempts' = 0
  /\ UNCHANGED <<phase, createdAt, clock, cutoff, covered>>

\* A failed attempt before settlement goes back to the start of the job.
Retry ==
  /\ sweep \in {"select", "settle"} /\ attempts < Retries
  /\ sweep' = "cut" /\ attempts' = attempts + 1 /\ selected' = {}
  /\ UNCHANGED <<phase, createdAt, clock, run, cutoff, covered>>

Next == (\E t \in T: Begin(t) \/ Insert(t) \/ Commit(t)) \/ Tick \/ Cut \/ Select \/ Settle \/ Done \/ Retry
Spec == Init /\ [][Next]_vars
TypeOK ==
  /\ phase \in [T -> {"new", "begun", "inserted", "committed"}]
  /\ createdAt \in [T -> 0..MaxClock]
  /\ clock \in 0..MaxClock /\ run \in 1..(Runs + 1)
  /\ sweep \in {"cut", "select", "settle", "done"}
  /\ cutoff \in [R -> 0..MaxClock]
  /\ selected \subseteq T /\ covered \subseteq T /\ attempts \in 0..Retries
SweepCoversCutoff ==
  \A r \in R: r < run =>
    \A t \in T: (phase[t] = "committed" /\ createdAt[t] < cutoff[r]) => t \in covered
====
