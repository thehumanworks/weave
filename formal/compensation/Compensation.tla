-------------------------- MODULE Compensation --------------------------
EXTENDS Naturals, FiniteSets, Sequences, TLC

CONSTANT Bug
ASSUME Bug \in {"none", "direct", "replay"}

Parents == [a |-> {}, b |-> {"a"}, c |-> {"a"}, d |-> {"b", "c"}]
Nodes == DOMAIN Parents
Plan == <<"a", "b", "c", "d">>
Position(n) == CHOOSE i \in DOMAIN Plan : Plan[i] = n

\* One writer. A stopped command loses its volatile worker state.
\* effects and order are observations, never inputs to the scheduler.
VARIABLES hooks, forward, frozen, undo, worker, effects, order, stable
journal == <<hooks, forward, frozen, undo>>
vars == <<journal, worker, effects, order, stable>>
Init ==
    /\ hooks \in SUBSET Nodes
    /\ forward = [n \in Nodes |-> "pending"]
    /\ frozen = FALSE
    /\ undo = [n \in Nodes |-> "waiting"]
    /\ worker = "off"
    /\ effects = [n \in Nodes |-> 0]
    /\ order = <<>>
    /\ stable = FALSE

Success == {n \in Nodes : forward[n] = "ok"}
Required == Success \cap hooks
Done == {n \in Nodes : undo[n] = "done"}
Complete == frozen /\ Required = Done
HasIntent == \E n \in Nodes : undo[n] = "intent"

\* Failed steps may be retried explicitly. Descendants stay pending until
\* their parents succeed. A lost forward attempt requires reconciliation.
Forward(n) ==
    /\ ~frozen
    /\ \/ /\ forward[n] \in {"pending", "failed"} /\ Parents[n] \subseteq Success
          /\ forward' = [forward EXCEPT ![n] = "running"]
       \/ /\ forward[n] = "running"
          /\ \E r \in {"ok", "failed", "unknown"} : forward' = [forward EXCEPT ![n] = r]
       \/ /\ forward[n] = "unknown"
          /\ \E r \in {"ok", "failed"} : forward' = [forward EXCEPT ![n] = r]
    /\ UNCHANGED <<hooks, frozen, undo, worker, effects, order, stable>>

Settled ==
    \A n \in Nodes :
        /\ forward[n] \notin {"running", "unknown"}
        /\ forward[n] = "pending" => ~(Parents[n] \subseteq Success)

Rollback ==
    /\ worker = "off"
    /\ IF frozen THEN ~Complete /\ ~HasIntent ELSE Settled
    /\ frozen' = TRUE
    /\ worker' = "scan"
    /\ UNCHANGED <<hooks, forward, undo, effects, order, stable>>

\* Filter the *whole* reversed plan, including paths through missing hooks.
\* The direct mutation wrongly checks just the immediate hooked children.
Candidate(n) ==
    /\ n \in Required \ Done
    /\ \A m \in Required \ Done :
        IF Bug = "direct" THEN n \notin Parents[m] ELSE Position(n) >= Position(m)

Issue(n) ==
    /\ worker = "scan" /\ Candidate(n)
    /\ undo' = [undo EXCEPT ![n] = "intent"]
    /\ worker' = "issued"
    /\ UNCHANGED <<hooks, forward, frozen, effects, order, stable>>

Effect(n) ==
    /\ worker = "issued" /\ undo[n] = "intent"
    /\ effects' = [effects EXCEPT ![n] = @ + 1]
    /\ worker' = "returned"
    /\ UNCHANGED <<journal, order, stable>>

Record(n, ok, next) ==
    /\ undo[n] = "intent"
    /\ undo' = [undo EXCEPT ![n] = IF ok THEN "done" ELSE "failed"]
    /\ order' = IF ok THEN Append(order, n) ELSE order
    /\ worker' = next
    /\ UNCHANGED <<hooks, forward, frozen, effects, stable>>

Stop ==
    /\ worker' = "off"
    /\ UNCHANGED <<journal, effects, order, stable>>

Drive ==
    \/ \E n \in Nodes :
        \/ Issue(n)
        \/ Effect(n)
        \/ /\ worker = "issued" /\ ~stable /\ Record(n, FALSE, "off")
        \/ /\ worker = "returned" /\ Record(n, TRUE, "scan")
    \/ /\ worker = "scan" /\ Complete /\ Stop
    \/ /\ worker # "off" /\ ~stable /\ Stop  \* crash at any instruction boundary

\* Only an operator can consult the outside world after a lost attempt.
\* The replay mutation lets a new worker blindly reissue an unknown hook.
Reconcile ==
    /\ worker = "off" /\ HasIntent
    /\ \/ \E n \in Nodes : Record(n, effects[n] > 0, "off")
       \/ /\ Bug = "replay"
          /\ worker' = "issued"
          /\ UNCHANGED <<journal, effects, order, stable>>

\* An optional environmental transition ends crashes and undo failures.
Stabilize ==
    /\ frozen /\ ~stable /\ stable' = TRUE
    /\ UNCHANGED <<journal, worker, effects, order>>

Next ==
    \/ \E n \in Nodes : Forward(n)
    \/ Rollback \/ Drive \/ Reconcile \/ Stabilize
    \/ Complete /\ worker = "off" /\ UNCHANGED vars

TypeOK ==
    /\ hooks \subseteq Nodes /\ frozen \in BOOLEAN /\ stable \in BOOLEAN
    /\ forward \in [Nodes -> {"pending", "running", "failed", "unknown", "ok"}]
    /\ undo \in [Nodes -> {"waiting", "intent", "failed", "done"}]
    /\ worker \in {"off", "scan", "issued", "returned"}
    /\ effects \in [Nodes -> Nat]
    /\ order \in Seq(Nodes)

\* Check dependency order directly on the graph. Its longest path has two edges.
Downstream(n, m) == n \in Parents[m] \/ \E p \in Parents[m] : n \in Parents[p]
DependencyOrder ==
    \A n \in Nodes : undo[n] # "waiting" =>
        \A m \in Required : Downstream(n, m) => m \in Done
TieBreak == undo.b # "waiting" /\ "c" \in Required => "c" \in Done
NoReplay == \A n \in Nodes : effects[n] <= 1
Consistent ==
    /\ frozen => Settled
    /\ worker # "off" => frozen
    /\ Cardinality({n \in Nodes : undo[n] \in {"failed", "intent"}}) <= 1
    /\ worker # "off" => (HasIntent <=> worker \in {"issued", "returned"})
    /\ {order[i] : i \in DOMAIN order} = Done /\ Len(order) = Cardinality(Done)
    /\ \A n \in Nodes :
        /\ undo[n] # "waiting" => frozen /\ n \in Required
        /\ n \in Done => effects[n] = 1
        /\ effects[n] = 1 => undo[n] \in {"done", "intent"}

Durable ==
    [][ /\ UNCHANGED hooks
        /\ frozen => frozen' /\ UNCHANGED forward
        /\ Done \subseteq Done'
        /\ worker = "off" /\ worker' # "off" => ~HasIntent /\ Rollback
        /\ \A n \in Nodes :
            /\ effects'[n] # effects[n] => undo[n] = "intent"
            /\ undo[n] = "intent" /\ undo'[n] = "failed" => worker' = "off"
      ]_vars

Spec == Init /\ [][Next]_vars /\ WF_vars(Drive)
Quiesces == (worker # "off") ~> (worker = "off")
Recovers == (WF_vars(Stabilize) /\ WF_vars(Rollback \/ Reconcile)) => (frozen ~> Complete)
Abandoned == WF_vars(Stabilize) => (frozen ~> Complete)

\* Export the actual acknowledgement sequence to a Rust fixture.
Join(s) == CASE Len(s) = 0 -> "-"
             [] Len(s) = 1 -> s[1]
             [] Len(s) = 2 -> s[1] \o s[2]
             [] Len(s) = 3 -> s[1] \o s[2] \o s[3]
             [] Len(s) = 4 -> s[1] \o s[2] \o s[3] \o s[4]
Key(ns) == Join(SelectSeq(Plan, LAMBDA n : n \in ns))
ExportOrders ==
    IF Complete THEN PrintT(<<Key(Success), Key(hooks), Join(order)>>) ELSE TRUE
=========================================================================
