----------------------------- MODULE Diamond -----------------------------
EXTENDS Naturals, FiniteSets, Sequences, TLC

CONSTANTS Bug, Export
ASSUME Bug \in {"none", "stale", "pending"} /\ Export \in BOOLEAN

Deps == [diff |-> {}, claude |-> {"diff"}, codex |-> {"diff"},
         pi |-> {"claude", "codex"}]
Nodes == DOMAIN Deps
Pending == [n \in Nodes |-> "P"]
Zeros == [n \in Nodes |-> 0]
EmptyInputs == [n \in Nodes |-> [p \in Deps[n] |-> <<p, 0>>]]

\* last[n] identifies the most recent successful output, even if stale.
\* starts and inputs are histories for the assertions, never readiness guards.
VARIABLES run, phase, last, starts, inputs
vars == <<run, phase, last, starts, inputs>>
Init ==
    /\ run = 1
    /\ phase = Pending
    /\ last = [n \in Nodes |-> <<n, 0>>]
    /\ starts = Zeros
    /\ inputs = EmptyInputs

\* PrintT returns TRUE. Each label is emitted only after its step is enabled.
Code(s) == s.diff \o s.claude \o s.codex \o s.pi
LogStep(action, n) ==
    IF Export THEN PrintT(<<Code(phase), action, n, Code(phase')>>) ELSE TRUE

\* Negative controls. Mask a failure with an old result, or lose the
\* failure notification while waiting for the sibling to finish.
Stale(n) == Bug = "stale" /\ run = 2 /\ n = "claude" /\ last.pi = <<"pi", 1>>
Dropped(n) == Bug = "pending" /\ n = "claude" /\ phase.codex = "R"
Available(n) == phase[n] = "S" \/ (Stale(n) /\ phase[n] = "F")
Ready(n) ==
    /\ phase[n] = "P"
    /\ Cardinality({p \in Nodes : phase[p] = "R"}) < 2
    /\ \A p \in Deps[n] : Available(p)

Start(n) ==
    /\ Ready(n)
    /\ phase' = [phase EXCEPT ![n] = "R"]
    /\ starts' = [starts EXCEPT ![n] = @ + 1]
    /\ inputs' = [inputs EXCEPT ![n] = [p \in Deps[n] |-> last[p]]]
    /\ UNCHANGED <<run, last>>
    /\ LogStep("start", n)

Succeed(n) ==
    /\ phase[n] = "R"
    /\ phase' = [phase EXCEPT ![n] = "S"]
    /\ last' = [last EXCEPT ![n] = <<n, run>>]
    /\ UNCHANGED <<run, starts, inputs>>
    /\ LogStep("succeed", n)

\* Every path in this graph has length at most two.
Downstream(n, m) == n \in Deps[m] \/ \E p \in Deps[m] : n \in Deps[p]
Fail(n) ==
    /\ phase[n] = "R"
    /\ phase' = [m \in Nodes |->
          IF m = n THEN "F"
          ELSE IF phase[m] = "P" /\ Downstream(n, m)
                  /\ ~Stale(n) /\ ~Dropped(n)
               THEN "B" ELSE phase[m]]
    /\ UNCHANGED <<run, last, starts, inputs>>
    /\ LogStep("fail", n)

Terminal == \A n \in Nodes : phase[n] \in {"S", "F", "B"}
Reset ==
    /\ Terminal /\ run = 1
    /\ run' = 2
    /\ phase' = Pending
    /\ starts' = Zeros
    /\ inputs' = EmptyInputs
    /\ UNCHANGED last
    /\ LogStep("reset", "-")

Launch == \E n \in Nodes : Start(n)
Return == \E n \in Nodes : Succeed(n) \/ Fail(n)
Done == run = 2 /\ Terminal
Next == Launch \/ Return \/ Reset \/ (Done /\ UNCHANGED vars)

TypeOK ==
    /\ run \in 1..2
    /\ phase \in [Nodes -> {"P", "R", "S", "F", "B"}]
    /\ \A n \in Nodes : last[n] \in {<<n, i>> : i \in 0..run}
Once == \A n \in Nodes : starts[n] = (IF phase[n] \in {"P", "B"} THEN 0 ELSE 1)
Publication == \A n \in Nodes : (last[n] = <<n, run>>) <=> (phase[n] = "S")
FreshInputs ==
    \A n \in Nodes : starts[n] > 0 =>
        /\ inputs[n] = [p \in Deps[n] |-> <<p, run>>]
        /\ \A p \in Deps[n] : phase[p] = "S"
EagerBlocking ==
    \A n \in Nodes : (phase[n] = "B") <=>
                     (\E p \in Deps[n] : phase[p] \in {"F", "B"})

Spec == Init /\ [][Next]_vars /\ WF_vars(Launch) /\ WF_vars(Return) /\ WF_vars(Reset)
Terminates == <>Done
ReadyRuns == \A i \in 1..2 : \A n \in Nodes :
             (run = i /\ Ready(n)) ~> (run = i /\ starts[n] = 1)
=============================================================================
