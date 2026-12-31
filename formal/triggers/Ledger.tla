----------------------------- MODULE Ledger ---------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Bug
ASSUME Bug \in {"none", "race", "split", "early", "busy", "orphan",
                "reply", "forget", "body", "snapshot", "catchup"}

\* Two foreground workers present eligible events. Run IDs are 1 and 2.
\* Each variation changes at most one part of the second event.
Workers == {1, 2}
Cases == {"clock", "hook", "minute", "delivery", "trigger", "kind",
          "workspace", "source", "body", "snapshot"}
VARIABLES variation, phase, receipts, runs
vars == <<variation, phase, receipts, runs>>
Init ==
    /\ variation \in Cases
    /\ phase = [i \in Workers |-> "ready"]
    /\ receipts = {} /\ runs = {}

Other(i) == 3 - i
Field(i, name) == IF i = 2 /\ variation = name THEN 2 ELSE 1
Scope(i) == <<Field(i, "workspace"), Field(i, "source")>>
Clock(i) == variation \in {"clock", "minute"} \/ Field(i, "kind") = 2
Delivery(i) == Field(i, IF Clock(i) THEN "minute" ELSE "delivery")
Identity(i) == <<Scope(i), Field(i, "trigger"), Clock(i), Delivery(i)>>
Held == {"pending", "worker", "interrupted", "unknown"}
Accepted == Held \cup {"done", "lost", "forgotten"}
Finished == {"refused", "busy", "missed", "duplicate", "conflict",
             "done", "lost", "forgotten", "interrupted", "unknown"}
Quiet == \A i \in Workers : phase[i] \in Finished

\* The unique key survives a new consent session. Neither a changed body
\* nor a source edit can turn a spent delivery into a fresh one.
Decision(i) ==
    LET j == Other(i)
        seen == j \in receipts /\ Identity(i) = Identity(j)
                /\ ~(Bug = "reply" /\ variation = "hook" /\ phase[j] = "lost")
                /\ ~(Bug \in {"body", "snapshot"} /\ Bug = variation)
        occupied == Scope(i) = Scope(j) /\ phase[j] \in Held /\ Bug # "busy"
                    /\ ~(Bug = "orphan" /\ phase[j] = "unknown")
    IN IF seen THEN IF Field(i, "body") = Field(j, "body") THEN "duplicate" ELSE "conflict"
       ELSE IF occupied THEN IF Clock(i) THEN "missed" ELSE "busy"
       ELSE "checked"

Set(i, state) == phase' = [phase EXCEPT ![i] = state] /\ UNCHANGED variation
Move(i, state) == Set(i, state) /\ UNCHANGED <<receipts, runs>>
Free(i) == phase[Other(i)] # "checked"
Check(i) ==
    /\ phase[i] = "ready"
    /\ Free(i) \/ Bug = "race"
    /\ Move(i, Decision(i))
Abort(i) == phase[i] = "checked" /\ Move(i, "refused")
Commit(i) ==
    /\ phase[i] = "checked" /\ Set(i, "pending")
    /\ runs' = runs \cup {i}
    /\ receipts' = IF Bug = "split" THEN receipts ELSE receipts \cup {i}
Dispatch(i) ==
    /\ Free(i)
    /\ phase[i] = "pending" \/ (Bug = "early" /\ phase[i] = "checked")
    /\ Move(i, "worker")
Finish(i) ==
    /\ Free(i)
    /\ \/ phase[i] \in {"pending", "worker"} /\ Move(i, "done")
       \/ phase[i] = "worker" /\ Move(i, "lost")
Crash(i) ==
    /\ phase[i] \in {"pending", "worker"}
    /\ Move(i, IF phase[i] = "worker" THEN "unknown" ELSE "interrupted")

\* No automatic recovery or internal queue. A busy webhook may be
\* redelivered from outside once the other run releases this source.
Repair(i) == Free(i) /\ phase[i] \in {"unknown", "interrupted"} /\ Move(i, "done")
Forget(i) ==
    /\ Free(i)
    /\ phase[i] \in {"done", "lost", "interrupted"} /\ Set(i, "forgotten")
    /\ runs' = runs \ {i}
    /\ receipts' = IF Bug = "forget" THEN receipts \ {i} ELSE receipts
Redeliver(i) ==
    /\ phase[i] = "busy" \/ (Bug = "catchup" /\ phase[i] = "missed")
    /\ phase[Other(i)] \notin Held /\ Move(i, "ready")

Tag(i) == phase[i] \o (IF i \in receipts THEN "R" ELSE "-")
                   \o (IF i \in runs THEN "J" ELSE "-")
Key == variation \o "/" \o Tag(1) \o "/" \o Tag(2)
Emit(i, name) == IF Bug = "none" THEN PrintT(<<Key, name \o ToString(i), Key'>>) ELSE TRUE
Progress == \E i \in Workers :
    \/ Check(i) /\ Emit(i, "check")
    \/ Abort(i) /\ Emit(i, "abort")
    \/ Commit(i) /\ Emit(i, "commit")
    \/ Dispatch(i) /\ Emit(i, "dispatch")
    \/ Finish(i) /\ Emit(i, "finish")
Next ==
    \/ Progress
    \/ \E i \in Workers :
        \/ Crash(i) /\ Emit(i, "crash")
        \/ Repair(i) /\ Emit(i, "repair")
        \/ Forget(i) /\ Emit(i, "forget")
        \/ Redeliver(i) /\ Emit(i, "redeliver")
    \/ Quiet /\ UNCHANGED vars

Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[] Quiet
Atomic == /\ receipts = {i \in Workers : phase[i] \in Accepted}
          /\ runs = {i \in receipts : phase[i] # "forgotten"}
Frozen == \A i \in Workers : phase[i] = "worker" => i \in runs \cap receipts
Unique == Identity(1) = Identity(2) => ~(\A i \in Workers : phase[i] \in Accepted)
Serial == Scope(1) = Scope(2) => ~(\A i \in Workers : phase[i] \in Held)
NoCatchup == [][\A i \in Workers : phase[i] = "missed" => phase'[i] = "missed"]_vars
=============================================================================
