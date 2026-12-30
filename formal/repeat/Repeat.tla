----------------------------- MODULE Repeat -----------------------------
EXTENDS Naturals, FiniteSets, Sequences, TLC

CONSTANTS Repeats, MaxSteps, Feedback, Fault, Export
ASSUME /\ Repeats \in Nat /\ MaxSteps \in Nat \ {0}
       /\ Feedback \in BOOLEAN /\ Export \in BOOLEAN
       /\ Fault \in {"none", "early", "stale", "oldBranch", "race", "failed",
                     "skip", "replay", "overflow", "missing"}

Nodes == {"start", "left", "right", "end"}
Arms == {"left", "right"}
Blank == [n \in Nodes |-> [state |-> "pending", attempt |-> 0, inputs |-> {}]]
VARIABLES past, row, spent, owner, crashed, repaired, exit
vars == <<past, row, spent, owner, crashed, repaired, exit>>
journal == Append(past, row)
round == Len(journal)
Init ==
    /\ past = <<>> /\ row = Blank /\ spent = [n \in Nodes |-> 0]
    /\ owner = "live" /\ crashed = FALSE /\ repaired = FALSE /\ exit = {}

At(state) == {n \in Nodes : row[n].state = state}
Complete(r) == \A n \in Arms : r[n].state \in {"ok", "skipped"}
Active(r) == {n \in Arms : r[n].state = "ok"}
Ready ==
    {n \in At("pending") :
        CASE n = "start" -> TRUE
          [] n \in Arms -> row.start.state = "ok"
          [] OTHER -> Complete(row) \/ (Fault = "race" /\ Active(row) # {})}
CanClose ==
    /\ exit = {}
    /\ \/ row.end.state = "ok"
       \/ Fault = "failed" /\ row.end.state = "failed"
       \/ Fault = "skip" /\ row.end.state = "skipped"
Quiet == Ready = {} /\ At("running") = {} /\ At("unknown") = {} /\ ~CanClose

\* Empty text and an unconnected input have different bindings.
Value(i, n) == <<i, n, journal[i][n].attempt>>
Context == <<0, "context", 0>>
Empty == <<0, "empty", 0>>
Inputs(n) ==
    CASE n = "start" ->
            {Context} \cup CASE ~Feedback -> {}
                             [] round = 1 -> IF Fault = "missing" THEN {} ELSE {Empty}
                             [] OTHER -> {Value(IF Fault = "stale" THEN 1 ELSE round-1, "end")}
      [] n \in Arms -> {Value(round, "start")}
      [] OTHER -> {Value(IF Fault = "oldBranch" /\ round > 1 /\ a = "left"
                           THEN round-1 ELSE round, a) : a \in Active(row)}

\* Project the actual bindings at the next dispatch, exit, or terminal End.
FeedbackSource(r) ==
    LET tokens == r.start.inputs \ {Context}
    IN IF tokens = {} THEN 0 ELSE (CHOOSE t \in tokens : TRUE)[1]
Emit(i, outcome, target, dest, source) ==
    IF Export /\ ~repaired THEN
        PrintT(<<ToString(Repeats), ToString(i), ToString(FeedbackSource(journal[i])),
                 outcome, target, ToString(dest), ToString(source)>>)
    ELSE TRUE

Dispatch(n) ==
    /\ n \in Ready
    /\ n = "end" => Active(row) # {}
    /\ UNCHANGED <<owner, past, crashed, repaired, exit>>
    /\ IF spent[n] < MaxSteps THEN
        /\ row' = [row EXCEPT ![n] = [state |-> "running",
                         attempt |-> @.attempt + 1, inputs |-> Inputs(n)]]
        /\ spent' = [spent EXCEPT ![n] = @ + 1]
        /\ IF n = "start" /\ round > 1
           THEN Emit(round-1, "ok", "start", round, FeedbackSource(row'))
           ELSE TRUE
       ELSE
        /\ row' = [row EXCEPT ![n].state = "limit"]
        /\ UNCHANGED spent

Record(n, outcome) ==
    /\ row' = [row EXCEPT ![n].state = outcome]
    /\ UNCHANGED <<owner, past, spent, crashed, repaired, exit>>
    /\ IF n = "end" /\ outcome # "ok"
       THEN Emit(round, outcome, IF outcome = "skipped" THEN "skip" ELSE "blocked", 0, 0)
       ELSE TRUE

\* A fixed external guard can exclude the first start. The two interior
\* guards are independent. A Join skips exactly when neither arm was selected.
Skip(n) ==
    /\ n \in Ready /\ row[n].attempt = 0
    /\ \/ n = "start" /\ round = 1
       \/ n \in Arms
       \/ n = "end" /\ Active(row) = {}
    /\ Record(n, "skipped")

Close ==
    /\ CanClose
    /\ UNCHANGED <<spent, owner, crashed, repaired>>
    /\ IF round < Repeats + 1 + (IF Fault = "overflow" THEN 1 ELSE 0)
          /\ Fault # "early" THEN
        /\ past' = journal /\ row' = Blank /\ UNCHANGED exit
       ELSE
        /\ exit' = {Value(round, "end")} /\ UNCHANGED <<past, row>>
        /\ Emit(round, "ok", "exit", 0, (CHOOSE t \in exit' : TRUE)[1])

Work ==
    /\ owner = "live"
    /\ \/ \E n \in Ready : Dispatch(n) \/ Skip(n)
       \/ \E n \in At("running") : \E out \in {"ok","failed"} : Record(n, out)
       \/ Close

Crash ==
    /\ owner = "live" /\ ~crashed /\ ~Quiet
    /\ owner' = "paused" /\ crashed' = TRUE
    /\ row' = [n \in Nodes |-> IF row[n].state = "running"
                 THEN [row[n] EXCEPT !.state = "unknown"] ELSE row[n]]
    /\ UNCHANGED <<past, spent, repaired, exit>>
Resolve ==
    /\ owner = "paused"
    /\ \E n \in At("unknown") : \E out \in {"ok","failed"} : Record(n, out)
Resume ==
    /\ owner = "paused" /\ (At("unknown") = {} \/ Fault = "replay")
    /\ owner' = "live"
    /\ row' = [n \in Nodes |-> IF row[n].state = "unknown"
                 THEN [row[n] EXCEPT !.state = "pending"] ELSE row[n]]
    /\ UNCHANGED <<past, spent, crashed, repaired, exit>>
Repair ==
    /\ owner = "live" /\ Quiet /\ ~repaired
    /\ \E roots \in SUBSET {n \in At("failed") : spent[n] < MaxSteps} :
        /\ roots # {}
        /\ row' = [n \in Nodes |-> IF n \in roots THEN [row[n] EXCEPT !.state = "pending"]
                                   ELSE row[n]]
    /\ repaired' = TRUE
    /\ UNCHANGED <<owner, past, spent, crashed, exit>>

Assist == Resolve \/ Resume
Next == Work \/ Crash \/ Assist \/ Repair \/ (Quiet /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Work)
Assisted == Spec /\ WF_vars(Assist)
Settles == <>[](Quiet \/ owner = "paused")
Terminates == <>[]Quiet

Barrier ==
    \A i \in 1..round : LET r == journal[i] IN
        /\ r.end.attempt > 0 => Complete(r) /\ Active(r) # {}
        /\ r.end.state = "skipped" => Complete(r) /\ Active(r) = {}
        /\ \A a \in Arms : r[a].state # "pending" => r.start.state = "ok"
FreshInputs ==
    \A i \in 1..round : LET r == journal[i] IN
        /\ r.start.attempt > 0 =>
            r.start.inputs = IF ~Feedback THEN {Context}
                             ELSE {Context, IF i = 1 THEN Empty ELSE Value(i-1, "end")}
        /\ \A a \in Arms : r[a].attempt > 0 => r[a].inputs = {Value(i, "start")}
        /\ r.end.attempt > 0 => r.end.inputs = {Value(i,a) : a \in Active(r)}
Counted ==
    /\ round \in 1..(Repeats+1)
    /\ \A i \in 1..Len(past) : past[i].end.state = "ok"
    /\ exit # {} => round = Repeats+1 /\ row.end.state = "ok" /\ exit = {Value(round,"end")}
WithinBudget ==
    \A n \in Nodes :
        /\ spent[n] \in 0..MaxSteps
        /\ spent[n] = Cardinality(UNION {{<<i,j>> : j \in 1..journal[i][n].attempt}
                                           : i \in 1..round})
Safety ==
    /\ Barrier /\ FreshInputs /\ Counted /\ WithinBudget
    /\ owner \in {"live", "paused"} /\ crashed \in BOOLEAN /\ repaired \in BOOLEAN
    /\ At("unknown") # {} => owner = "paused"
    /\ owner = "paused" => At("running") = {}
    /\ \A n \in At("skipped") : row[n].attempt = 0
    /\ \A n \in At("limit") : spent[n] = MaxSteps
    /\ Quiet => exit # {} \/ At("failed") # {} \/ At("limit") # {}
                \/ row.start.state = "skipped" \/ row.end.state = "skipped"
Stable ==
    /\ \A i \in 1..Len(past) : journal'[i] = past[i]
    /\ \A n \in Nodes : row[n].state \in {"ok", "skipped", "limit"} =>
          journal'[round][n] = row[n]
    /\ \A n \in At("unknown") :
          journal'[round][n].state \in {"unknown", "failed", "ok"}
    /\ At("unknown") # {} => owner' = "paused"
    /\ \A n \in At("failed") : row'[n].state = "pending" => Quiet /\ ~repaired /\ repaired'
    /\ exit # {} => exit' = exit
NoReplay == [][Stable]_vars
=============================================================================
