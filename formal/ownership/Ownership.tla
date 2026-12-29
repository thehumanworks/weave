---------------------------- MODULE Ownership ----------------------------
EXTENDS Naturals, FiniteSets, Sequences

CONSTANTS Limit, Bug
ASSUME Limit \in Nat \ {0} /\ Bug \in {"none", "race", "stale", "replay", "early"}

Clients == {"A", "B"}
Phases == {"ready", "intent", "unknown", "failed", "succeeded"}

\* Durable fields, then client snapshots, OS lock and holder's local step.
\* child and effects describe the external world. starts is launch history.
VARIABLES rev, phase, attempt, value, seen, owners, step, child, effects, starts
journal == <<rev, phase, attempt, value>>
vars == <<journal, seen, owners, step, child, effects, starts>>
Snapshot == <<phase, rev>>

Init ==
    /\ rev = 0 /\ phase = "ready" /\ attempt = 0 /\ value = 0
    /\ seen = [p \in Clients |-> Snapshot]
    /\ owners = {} /\ step = "inspect"
    /\ child = "idle" /\ effects = 0 /\ starts = <<>>

Read(p) ==
    /\ p \notin owners /\ seen[p] # Snapshot
    /\ seen' = [seen EXCEPT ![p] = Snapshot]
    /\ UNCHANGED <<journal, owners, step, child, effects, starts>>

\* The token check happens inside the lock. Rejected requests stutter.
Acquire(p) ==
    /\ p \notin owners /\ (owners = {} \/ Bug = "race")
    /\ seen[p][1] = phase
    /\ seen[p][2] = rev \/ (Bug = "stale" /\ phase = "unknown")
    /\ owners' = owners \cup {p}
    /\ UNCHANGED <<journal, seen, step, child, effects, starts>>

CanStart == phase \in {"ready", "failed"} /\ attempt < Limit
Replay == Bug = "replay" /\ phase = "unknown" /\ child # "running" /\ attempt < Limit
Begin(p) ==
    /\ p \in owners /\ step = "inspect"
    /\ CanStart \/ Replay
    /\ rev' = rev + 1 /\ phase' = "intent" /\ attempt' = attempt + 1 /\ value' = 0
    /\ seen' = [seen EXCEPT ![p] = Snapshot']
    /\ step' = "launch" /\ child' = "idle"
    /\ UNCHANGED <<owners, effects, starts>>

Launch ==
    /\ step = "launch" \/ (Bug = "early" /\ owners # {} /\ CanStart)
    /\ child' = "running" /\ step' = "wait"
    /\ starts' = Append(starts, <<attempt, phase>>)
    /\ UNCHANGED <<journal, owners, seen, effects>>

\* A child can finish even after its owner has crashed.
Return(ok) ==
    /\ child = "running"
    /\ child' = IF ok THEN "ok" ELSE "error"
    /\ effects' = IF ok THEN effects + 1 ELSE effects
    /\ UNCHANGED <<journal, owners, seen, step, starts>>

Release ==
    /\ owners' = {} /\ step' = "inspect"
    /\ UNCHANGED <<seen, child, effects, starts>>

Crash ==
    /\ step \in {"launch", "wait"}
    /\ Release /\ UNCHANGED journal

\* One commit releases the lock after publishing the outcome and value.
Commit(result) ==
    /\ owners # {}
    /\ rev' = rev + 1 /\ phase' = result /\ attempt' = attempt
    /\ value' = IF result = "succeeded" THEN attempt ELSE 0
    /\ Release

Recover ==
    /\ step = "inspect" /\ phase = "intent"
    /\ Commit("unknown")

Outcome == IF child = "ok" THEN "succeeded" ELSE "failed"
Finish ==
    /\ step = "wait" /\ child \in {"ok", "error"}
    /\ Commit(Outcome)

\* An explicit decision after checking the real world, including orphans.
Resolve ==
    /\ step = "inspect" /\ phase = "unknown" /\ child # "running"
    /\ Commit(Outcome)

Progress ==
    \/ \E p \in Clients : Read(p) \/ Begin(p)
                        \/ ((phase \in {"ready", "intent"} \/ Replay) /\ Acquire(p))
    \/ Launch \/ Recover \/ Finish \/ Resolve
    \/ \E ok \in BOOLEAN : Return(ok)

\* Only an operator can admit a new retry or reconciliation.
Request ==
    /\ (phase = "failed" /\ CanStart) \/ (phase = "unknown" /\ child # "running")
    /\ \E p \in Clients : Acquire(p)

Quiet ==
    /\ owners = {} /\ child # "running"
    /\ phase \in {"failed", "unknown", "succeeded"}

Background == Progress \/ Crash \/ (Quiet /\ UNCHANGED vars)
Next == Background \/ Request
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[]Quiet

TypeOK ==
    /\ phase \in Phases /\ attempt \in 0..Limit /\ rev \in 0..(3 * Limit)
    /\ owners \subseteq Clients /\ seen \in [Clients -> Phases \X (0..rev)]
    /\ step \in {"inspect", "launch", "wait"}
    /\ child \in {"idle", "running", "ok", "error"}
Exclusive == Cardinality(owners) <= 1
Current == \A p \in owners : seen[p] = Snapshot
IntentFirst ==
    /\ step # "inspect" => (owners # {} /\ phase = "intent")
    /\ \A i \in 1..Len(starts) :
        /\ starts[i] \in (1..attempt) \X {"intent"}
        /\ i > 1 => starts[i-1][1] < starts[i][1]
Publication ==
    /\ value = (IF phase = "succeeded" THEN attempt ELSE 0)
    /\ phase = "succeeded" => (child = "ok" /\ effects = 1 /\ value > 0)
NoReplay == effects <= 1

\* Check the journal independently of whether a child caused an effect.
Changes ==
    /\ phase = "unknown" =>
         /\ UNCHANGED <<attempt, starts>>
         /\ phase' # phase => (owners # {} /\ child # "running" /\ phase' = Outcome)
    /\ phase = "intent" /\ step = "inspect" => phase' \in {"intent", "unknown"}
    /\ attempt' # attempt => (CanStart /\ phase' = "intent" /\ attempt' = attempt + 1)
    /\ journal' # journal => (owners # {} /\ rev' = rev + 1)
ValidChanges == [][Changes]_vars
=============================================================================
