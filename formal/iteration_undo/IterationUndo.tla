-------------------------- MODULE IterationUndo --------------------------
EXTENDS Naturals, FiniteSets, Sequences, TLC

CONSTANT Bug
ASSUME Bug \in {"none", "collapse", "skipped", "oldest", "replay", "blind", "forget"}

\* Project the expanded plan onto tasks that can have shell hooks. The
\* decision and feedback steps between occurrences have no hooks.
Plan == <<"seed", "generate/@1", "generate/@2", "publish">>
Slots == DOMAIN Plan
Task == <<"seed", "generate", "generate", "publish">>
Tasks == {Task[i] : i \in Slots}

\* Terminal snapshots. S has a value, K was skipped, F failed, B was
\* blocked. An exit after round one skips round two. No selection or
\* exhausting the bound after round two skips publication.
Snapshots ==
    {<<"F","B","B","B">>, <<"S","F","B","B">>, <<"S","S","F","B">>}
    \cup {<<"S","S",second,publish>> :
             second \in {"K","S"}, publish \in {"S","F","K"}}

VARIABLES hooks, forward, frozen, undo, worker, effects, order, stable
journal == <<hooks, forward, frozen, undo>>
vars == <<journal, worker, effects, order, stable>>
Init ==
    /\ hooks \in SUBSET Tasks
    /\ forward \in Snapshots
    /\ frozen = FALSE
    /\ undo = [i \in Slots |-> "waiting"]
    /\ worker = "off"
    /\ effects = [i \in Slots |-> 0]
    /\ order = <<>>
    /\ stable = FALSE

Required == {i \in Slots : forward[i] = "S" /\ Task[i] \in hooks}
Done == {i \in Slots : undo[i] = "done"}
Intent == {i \in Slots : undo[i] = "intent"}
Failed == {i \in Slots : undo[i] = "failed"}

\* Each occurrence has its own durable acknowledgement. The collapse
\* fault uses the logical task key instead, losing an older occurrence.
Remaining ==
    {i \in Slots :
        /\ Task[i] \in hooks
        /\ forward[i] = "S" \/ (Bug = "skipped" /\ forward[i] = "K")
        /\ Bug = "forget" \/
            (\A j \in Done : IF Bug = "collapse" THEN Task[i] # Task[j] ELSE i # j)}
Complete == frozen /\ Remaining = {}

\* Only the operator can use external evidence. A retry of a failed
\* command requires checking it did not already apply its effect.
Rollback ==
    /\ worker = "off" /\ Remaining # {}
    /\ Intent = {} \/ Bug = "replay"
    /\ Bug = "blind" \/ (\A i \in Failed : effects[i] = 0)
    /\ frozen' = TRUE /\ worker' = "scan"
    /\ UNCHANGED <<hooks, forward, undo, effects, order, stable>>

Issue(i) ==
    /\ worker = "scan" /\ i \in Remaining
    /\ \A j \in Remaining : IF Bug = "oldest" THEN i <= j ELSE i >= j
    /\ undo' = [undo EXCEPT ![i] = "intent"]
    /\ worker' = "issued"
    /\ UNCHANGED <<hooks, forward, frozen, effects, order, stable>>

Apply(i) ==
    /\ worker = "issued" /\ i \in Intent
    \* Saturate after the first duplicate, even for unlimited blind retries.
    /\ effects' = [effects EXCEPT ![i] = IF @ = 2 THEN 2 ELSE @ + 1]
    /\ worker' = "applied"
    /\ UNCHANGED <<journal, order, stable>>

Record(i, ok, next) ==
    /\ undo' = [undo EXCEPT ![i] = IF ok THEN "done" ELSE "failed"]
    /\ order' = IF ok THEN Append(order, Plan[i]) ELSE order
    /\ worker' = next
    /\ UNCHANGED <<hooks, forward, frozen, effects, stable>>

Stop ==
    /\ worker' = "off"
    /\ UNCHANGED <<journal, effects, order, stable>>

Drive ==
    \/ \E i \in Slots : Issue(i) \/ Apply(i)
    \/ \E i \in Intent :
        \/ /\ worker = "applied" /\ Record(i, TRUE, "scan")
        \/ /\ worker \in {"issued","applied"} /\ ~stable /\ Record(i, FALSE, "off")
    \/ /\ worker = "scan" /\ Complete /\ Stop
    \/ /\ worker # "off" /\ ~stable /\ Stop

\* Owner loss leaves an intent with unknown outcome. Failed hooks with
\* evidence of an effect also support explicit confirmation.
Resolve ==
    /\ worker = "off"
    /\ \E i \in Slots :
        /\ i \in Intent \/ (i \in Failed /\ effects[i] > 0)
        /\ Record(i, effects[i] > 0, "off")

Stabilize ==
    /\ frozen /\ ~stable /\ stable' = TRUE
    /\ UNCHANGED <<journal, worker, effects, order>>

Next ==
    \/ Rollback \/ Drive \/ Resolve \/ Stabilize
    \/ worker = "off" /\ Remaining = {} /\ UNCHANGED vars

TypeOK ==
    /\ hooks \subseteq Tasks /\ forward \in Snapshots
    /\ frozen \in BOOLEAN /\ stable \in BOOLEAN
    /\ undo \in [Slots -> {"waiting","intent","failed","done"}]
    /\ worker \in {"off","scan","issued","applied"}
    /\ effects \in [Slots -> 0..2]
    /\ order \in Seq({Plan[i] : i \in Slots})

Eligible == Done \cup Intent \cup Failed \subseteq Required
NewestFirst ==
    \A i \in Slots : undo[i] # "waiting" =>
        \A j \in Required : j > i => j \in Done
AllOccurrences == Complete => Done = Required
NoReplay == \A i \in Slots : effects[i] <= 1
Remembered == {order[k] : k \in DOMAIN order} = {Plan[i] : i \in Done}
Consistent ==
    /\ ~frozen => worker = "off" /\ Done \cup Intent \cup Failed = {}
    /\ Cardinality(Failed \cup Intent) <= 1
    /\ worker # "off" => (Intent # {} <=> worker \in {"issued","applied"})
    /\ Len(order) = Cardinality(Done)
    /\ \A i \in Slots :
        /\ i \in Done => effects[i] > 0
        /\ effects[i] > 0 => i \in Done \cup Intent \cup Failed

Durable ==
    [][ /\ UNCHANGED <<hooks, forward>>
        /\ frozen => frozen'
        /\ Done \subseteq Done'
        /\ worker = "off" /\ worker' # "off" => Intent = {} /\ Rollback
        /\ \A i \in Slots :
            /\ effects'[i] # effects[i] => i \in Intent
            /\ i \in Intent /\ i \in Failed' => worker' = "off"
            /\ i \in Failed /\ i \notin Failed' => Issue(i) \/ Resolve
      ]_vars

Spec == Init /\ [][Next]_vars /\ WF_vars(Drive)
Quiesces == (worker # "off") ~> (worker = "off")
Recovers == (WF_vars(Stabilize) /\ WF_vars(Rollback \/ Resolve)) => (frozen ~> Complete)
Abandoned == WF_vars(Stabilize) => (frozen ~> Complete)

\* Export actual acknowledgement IDs, including those recorded by Resolve.
Concat(s) == s[1] \o s[2] \o s[3] \o s[4]
RECURSIVE Join(_)
Join(s) == CASE Len(s) = 0 -> "-"
             [] Len(s) = 1 -> Head(s)
             [] OTHER -> Head(s) \o "," \o Join(Tail(s))
ExportOrders ==
    IF worker = "off" /\ Remaining = {} THEN
        PrintT(<<Concat(forward),
                 Concat([i \in Slots |-> IF Task[i] \in hooks THEN "1" ELSE "0"]),
                 Join(order)>>)
    ELSE TRUE
=========================================================================
