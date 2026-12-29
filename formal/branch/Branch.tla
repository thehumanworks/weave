------------------------------ MODULE Branch ------------------------------
EXTENDS Naturals, FiniteSets, TLC

CONSTANT Fault
\* d decides. u is an independent, unconditional input to l.
\* l and r are ordinary tasks. j joins selected inputs. t uses j.
Deps == [d |-> {}, u |-> {}, l |-> {"d", "u"}, r |-> {"d"},
         j |-> {"l", "r"}, t |-> {"j"}]
Nodes == DOMAIN Deps
Arms == Deps.j
Bad == {"F", "C", "B"}
Pending == [n \in Nodes |-> "P"]
Zero == [n \in Nodes |-> 0]
Empty == [n \in Nodes |-> {}]

\* A successful decision is abstracted by its selected set, including {}.
\* stamp identifies the run that published each successful value.
VARIABLES run, phase, selected, stopped, repaired, stamp, consumed, attempts
vars == <<run, phase, selected, stopped, repaired, stamp, consumed, attempts>>
Init ==
    /\ run = 1 /\ phase = Pending /\ selected = {}
    /\ stopped = FALSE /\ repaired = FALSE
    /\ stamp = Zero /\ consumed = Empty /\ attempts = Zero

Inactive(n, p, a) ==
    IF n \in Arms THEN p.d = "S" /\ n \notin a
    ELSE IF n = "j" THEN p.l = "X" /\ p.r = "X"
    ELSE n = "t" /\ p.j = "X"
Parents(n, p) == {i \in Deps[n] : p[i] # "X"}
Available(n, p, a) ==
    /\ ~Inactive(n, p, a)
    /\ IF n = "j" /\ Fault = "early" THEN \E i \in Arms : p[i] = "S"
       ELSE IF n = "j" /\ Fault = "wait" THEN \A i \in Arms : p[i] = "S"
       ELSE \A i \in Parents(n, p) : p[i] = "S"

\* A failed u cannot determine l while its route is unresolved.
\* Settlement follows the four levels of the graph in a single transition.
Close(n, p, a, stop) ==
    IF p[n] # "P" THEN p[n]
    ELSE IF Inactive(n, p, a) THEN "X"
    ELSE IF n = "l" /\ p.d \in {"P","R"} /\ Fault # "eager" THEN "P"
    ELSE IF \E i \in Deps[n] : p[i] \in Bad THEN "B"
    ELSE IF stop /\ Available(n, p, a) THEN "C"
    ELSE "P"
Settle(p, a, stop) ==
    LET roots == [p EXCEPT !.d = Close("d", p, a, stop), !.u = Close("u", p, a, stop)]
        arms == [roots EXCEPT !.l = Close("l", roots, a, stop), !.r = Close("r", roots, a, stop)]
        join == [arms EXCEPT !.j = Close("j", arms, a, stop)]
    IN [join EXCEPT !.t = Close("t", join, a, stop)]

Ready(n) ==
    /\ ~stopped /\ phase[n] = "P" /\ Available(n, phase, selected)
    /\ Cardinality({i \in Nodes : phase[i] = "R"}) < 2
Start(n) ==
    /\ Ready(n)
    /\ phase' = [phase EXCEPT ![n] = "R"]
    /\ consumed' = [consumed EXCEPT ![n] = {<<i, stamp[i]>> : i \in Parents(n, phase)}]
    /\ attempts' = [attempts EXCEPT ![n] = @ + 1]
    /\ UNCHANGED <<run, selected, stopped, repaired, stamp>>
Finish(n, ok) ==
    LET result == IF ok THEN "S" ELSE IF stopped THEN "C" ELSE "F"
    IN  /\ phase[n] = "R"
        /\ selected' \in (IF n = "d" /\ ok THEN SUBSET Arms ELSE {selected})
        /\ stamp' = IF ok THEN [stamp EXCEPT ![n] = run] ELSE stamp
        /\ phase' = Settle([phase EXCEPT ![n] = result], selected', stopped)
        /\ UNCHANGED <<run, stopped, repaired, consumed, attempts>>
Terminal == \A n \in Nodes : phase[n] \notin {"P", "R"}
Stop ==
    /\ ~stopped /\ ~Terminal /\ stopped' = TRUE
    /\ phase' = Settle(phase, selected, TRUE)
    /\ UNCHANGED <<run, selected, repaired, stamp, consumed, attempts>>

\* A repair resets one failed/cancelled node or all of them. Recompute
\* blocked nodes from their remaining causes. Never reopen a success or skip.
Failures == {n \in Nodes : phase[n] \in {"F", "C"}}
Retry ==
    /\ Terminal /\ ~repaired /\ Failures # {}
    /\ repaired' = TRUE /\ stopped' = FALSE
    /\ \E roots \in {{n} : n \in Failures} \cup {Failures} :
        LET reset == [n \in Nodes |-> IF n \in roots \/ phase[n] = "B"
                                      THEN "P" ELSE phase[n]]
        IN  /\ phase' = Settle(reset, selected, FALSE)
            /\ consumed' = [n \in Nodes |-> IF n \in roots THEN {} ELSE consumed[n]]
    /\ selected' = IF Fault = "flip" /\ phase.d = "S" THEN Arms \ selected ELSE selected
    /\ UNCHANGED <<run, stamp, attempts>>
Fresh ==
    LET reuse == Fault = "stale" /\ phase.d = "S"
    IN  /\ Terminal /\ run = 1 /\ run' = 2
        /\ stopped' = FALSE /\ repaired' = FALSE
        /\ phase' = IF reuse THEN Settle([Pending EXCEPT !.d = "S"], selected, FALSE)
                             ELSE Pending
        /\ selected' = IF reuse THEN selected ELSE {}
        /\ stamp' = IF reuse THEN [Zero EXCEPT !.d = stamp.d] ELSE Zero
        /\ attempts' = Zero /\ consumed' = Empty

Launch == \E n \in Nodes : Start(n)
Return == \E n \in Nodes : \E ok \in BOOLEAN : Finish(n, ok)
Next == Launch \/ Return \/ Stop \/ Retry \/ Fresh \/ (Terminal /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Launch) /\ WF_vars(Return)

\* Independent per-node oracle for the graph above.
Skipped ==
    /\ (phase.l = "X") = (phase.d = "S" /\ "l" \notin selected)
    /\ (phase.r = "X") = (phase.d = "S" /\ "r" \notin selected)
    /\ (phase.j = "X") = (phase.d = "S" /\ selected = {})
    /\ (phase.t = "X") = (phase.d = "S" /\ selected = {})
RightOnly ==
    phase.u = "F" /\ selected = {"r"} /\ phase.r = "S" =>
        phase.l = "X" /\ phase.j # "B"
Blocked ==
    /\ (phase.l = "B") = (phase.d \in Bad \/
                            (phase.d = "S" /\ "l" \in selected /\ phase.u \in Bad))
    /\ (phase.r = "B") = (phase.d \in Bad)
    /\ (phase.j = "B") = (phase.l \in Bad \/ phase.r \in Bad)
    /\ (phase.t = "B") = (phase.j \in Bad)
ExactInputs ==
    \A n \in Nodes : (phase[n] \in {"R","S","F"} \/ consumed[n] # {}) =>
        LET required == IF n = "j" THEN selected ELSE Deps[n]
        IN  /\ n = "j" => required # {}
            /\ n \in Arms => n \in selected
            /\ \A i \in required : phase[i] = "S"
            /\ consumed[n] = {<<i, run>> : i \in required}
Safety ==
    /\ Skipped /\ RightOnly /\ Blocked /\ ExactInputs
    /\ phase \in [Nodes -> {"P","R","S","F","B","X","C"}]
    /\ phase.d \notin {"B","X"} /\ phase.u \notin {"B","X"}
    /\ selected \subseteq Arms /\ (phase.d # "S" => selected = {})
    /\ Cardinality({n \in Nodes : phase[n] = "R"}) <= 2
    /\ \A n \in Nodes :
        /\ stamp[n] = (IF phase[n] = "S" THEN run ELSE 0)
        /\ attempts[n] \in 0..(IF repaired THEN 2 ELSE 1)
        /\ phase[n] = "X" => attempts[n] = 0 /\ consumed[n] = {}
        /\ phase[n] \in {"R","S","F"} => attempts[n] > 0
Stable ==
    run' = run =>
        /\ phase.d = "S" => selected' = selected
        /\ \A n \in Nodes :
            /\ phase[n] \in {"S","X"} =>
                UNCHANGED <<phase[n], stamp[n], consumed[n], attempts[n]>>
            /\ attempts'[n] # attempts[n] => ~stopped /\ phase[n] = "P" /\ phase'[n] = "R"
PreservesDecisions == [][Stable]_vars
Quiesces == <>[]Terminal
ReadyRuns == \A n \in Nodes : Ready(n) ~> (phase[n] = "R" \/ stopped)

\* Project terminal outcomes when only u, l and r may fail.
Endings ==
    IF run = 1 /\ ~repaired /\ ~stopped /\ Terminal /\ phase.d = "S" /\
       phase.j # "F" /\ phase.t # "F"
    THEN LET mask == CASE selected = {} -> "-"
                       [] selected = {"l"} -> "l"
                       [] selected = {"r"} -> "r"
                       [] OTHER -> "lr"
         IN PrintT(<<mask, phase.u, phase.l, phase.r, phase.j, phase.t>>)
    ELSE TRUE
=============================================================================
