---------------------------- MODULE Iteration ----------------------------
EXTENDS Naturals, FiniteSets, Sequences, TLC

CONSTANTS MaxIterations, MaxSteps, Fault, Export
ASSUME /\ MaxIterations \in Nat \ {0} /\ MaxSteps \in Nat \ {0}
       /\ Fault \in {"none", "stale", "local", "refund", "overflow", "replay", "unknown"}
       /\ Export \in BOOLEAN

\* One immutable run. Older rows stay addressable for recovery and undo.
\* Project away blocked and skipped descendants. Only eligible work starts.
Parents == [loop |-> {}, generate |-> {"loop"}, left |-> {"generate"},
            right |-> {"generate"}, join |-> {"left", "right"},
            decide |-> {"join"}, publish |-> {"decide"}]
Nodes == DOMAIN Parents
Choices == {"again", "publish", "none"}
Success == Choices \cup {"ok"}
Bad == {"failed", "cancelled"}
Blank == [n \in Nodes |-> [state |-> "pending", attempt |-> 0, inputs |-> {}]]

VARIABLES past, row, spent, owner, crashed, repaired
vars == <<past, row, spent, owner, crashed, repaired>>
journal == Append(past, row)
round == Len(journal)
Init ==
    /\ past = <<>> /\ row = Blank /\ spent = [n \in Nodes |-> 0]
    /\ owner = "live" /\ crashed = FALSE /\ repaired = FALSE

Ready(r) ==
    {n \in Nodes : r[n].state = "pending" /\
        IF n = "publish" THEN r.decide.state = "publish"
        ELSE \A p \in Parents[n] : r[p].state = "ok"}
At(state) == {n \in Nodes : row[n].state = state}
Quiet == Ready(row) = {} /\ At("running") = {} /\ At("unknown") = {}
Exhausted == row.decide.state = "again" /\ round = MaxIterations

\* A token identifies the exact committed value, including the local attempt.
\* The exclusive decision forwards its input unchanged on either active arm.
Value(i, n) == <<i, n, journal[i][n].attempt>>
Seed == <<0, "seed", 0>>
Context == <<0, "context", 0>>
Inputs(n) ==
    CASE n = "loop" -> IF round = 1 THEN {Seed} ELSE past[round-1].decide.inputs
      [] n = "generate" -> row.loop.inputs \cup {Context}
      [] n = "publish" -> row.decide.inputs
      [] Fault = "stale" /\ n = "join" /\ round > 1 ->
            {Value(round-1, "left"), Value(round, "right")}
      [] OTHER -> {Value(round, p) : p \in Parents[n]}

\* Export the first consumer of the decision, including the source of its
\* actual binding. Terminal choices have no consumer. Discard manual repairs.
Emit(i, arm, next, target, source) ==
    PrintT(<<ToString(MaxIterations), ToString(i), arm, next,
             ToString(target), ToString(source)>>)
LogStart(n) ==
    IF Export /\ ~repaired /\ (n = "publish" \/ (n = "loop" /\ round > 1)) THEN
        LET i == IF n = "publish" THEN round ELSE round - 1
            token == CHOOSE t \in row'[n].inputs : TRUE
        IN Emit(i, journal[i].decide.state, n, round, token[1])
    ELSE TRUE

\* Charge a potential effect when its intent commits. A crash before spawn
\* and a crash after the effect have the same durable representation.
Dispatch(n) ==
    /\ owner = "live" /\ n \in Ready(row)
    /\ UNCHANGED <<owner, past, crashed, repaired>>
    /\ IF (IF Fault = "local" THEN row[n].attempt ELSE spent[n]) < MaxSteps THEN
        /\ row' = [row EXCEPT ![n] = [state |-> "running",
                         attempt |-> @.attempt + 1, inputs |-> Inputs(n)]]
        /\ spent' = [spent EXCEPT ![n] = @ + 1]
        /\ LogStart(n)
       ELSE
        /\ row' = [row EXCEPT ![n].state = "limit"]
        /\ UNCHANGED spent

\* Cancellation closes the ready frontier and drains active workers. A
\* success racing the stop remains available to a subsequent repair.
StopReady(r) ==
    [n \in Nodes |-> IF n \in Ready(r) THEN [r[n] EXCEPT !.state = "cancelled"]
                     ELSE r[n]]
Stop ==
    /\ owner = "live" /\ ~Quiet
    /\ owner' = "stopping" /\ row' = StopReady(row)
    /\ UNCHANGED <<past, spent, crashed, repaired>>

Outcomes(n) ==
    (IF n = "decide" THEN Choices ELSE {"ok"})
      \cup {IF owner = "stopping" THEN "cancelled" ELSE "failed"}

\* A single commit fixes the result and the next eligible occurrence. There
\* is no separate user-maintained cursor to advance again after a crash.
Record(n, outcome) ==
    LET saved == [row EXCEPT ![n].state = outcome]
        advance == outcome = "again" /\ (round < MaxIterations \/ Fault = "overflow")
        next == IF advance THEN Blank ELSE saved
    IN  /\ past' = IF advance THEN Append(past, saved) ELSE past
        /\ row' = IF owner = "stopping" THEN StopReady(next) ELSE next
        /\ spent' = IF Fault = "refund" /\ row[n].state = "unknown" /\ outcome = "failed"
                    THEN [spent EXCEPT ![n] = @ - 1] ELSE spent
        /\ UNCHANGED <<owner, crashed, repaired>>
        /\ IF Export /\ ~repaired /\ (outcome = "none" \/ (outcome = "again" /\ ~advance))
           THEN Emit(round, outcome, IF outcome = "none" THEN "skip" ELSE "limit", 0, 0)
           ELSE TRUE

Finish == \E n \in At("running") : \E out \in Outcomes(n) : Record(n, out)
Crash ==
    /\ ~crashed /\ ~Quiet
    /\ owner' = "paused" /\ crashed' = TRUE
    /\ row' = [n \in Nodes |->
          IF row[n].state = "running" THEN [row[n] EXCEPT !.state = "unknown"]
          ELSE row[n]]
    /\ UNCHANGED <<past, spent, repaired>>

\* Operator supplies one validated result at a time after checking quiescence.
Resolve ==
    /\ owner = "paused"
    /\ \E n \in At("unknown") : \E out \in Outcomes(n) : Record(n, out)
Resume ==
    /\ owner = "paused" /\ ~Quiet
    /\ At("unknown") = {} \/ Fault = "unknown"
    /\ owner' = "live"
    /\ row' = [n \in Nodes |->
        IF row[n].state = "unknown" \/ (Fault = "replay" /\ row[n].state = "publish")
        THEN [row[n] EXCEPT !.state = "pending"] ELSE row[n]]
    /\ UNCHANGED <<past, spent, crashed, repaired>>

\* Explore one explicit retry command, including a selected reviewer or both.
Repair ==
    /\ Quiet /\ ~repaired
    /\ \E roots \in SUBSET {n \in Nodes : row[n].state \in Bad /\ spent[n] < MaxSteps} :
        /\ roots # {}
        /\ row' = [n \in Nodes |-> IF n \in roots THEN [row[n] EXCEPT !.state = "pending"]
                                   ELSE row[n]]
    /\ owner' = "live" /\ repaired' = TRUE
    /\ UNCHANGED <<past, spent, crashed>>

Work == (\E n \in Nodes : Dispatch(n)) \/ Finish
Assist == Resolve \/ Resume
Next == Work \/ Stop \/ Crash \/ Assist \/ Repair \/ (Quiet /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Work)
Assisted == Spec /\ WF_vars(Assist)
Settles == <>[](Quiet \/ owner = "paused")
Terminates == <>[]Quiet

\* Recount starts independently of dispatch's cached budget.
Charged(n) ==
    Cardinality(UNION {{<<i, j>> : j \in 1..journal[i][n].attempt} : i \in 1..round})
WithinBudget == \A n \in Nodes : Charged(n) = spent[n] /\ spent[n] <= MaxSteps
WithinLoop ==
    /\ round \in 1..MaxIterations
    /\ \A i \in 1..Len(past) :
         past[i].decide.state = "again" /\ past[i].publish.attempt = 0
    /\ row.decide.state = "again" => Exhausted
    /\ Exhausted => Quiet /\ row.publish.attempt = 0
FreshInputs ==
    \A i \in 1..round : \A n \in Nodes :
        LET r == journal[i] IN r[n].attempt > 0 =>
            /\ \A p \in Parents[n] : r[p].state \in Success
            /\ CASE n = "loop" ->
                     r[n].inputs = IF i = 1 THEN {Seed} ELSE {Value(i-1, "join")}
                 [] n = "generate" -> r[n].inputs = r.loop.inputs \cup {Context}
                 [] n = "publish" ->
                     r.decide.state = "publish" /\ r[n].inputs = {Value(i, "join")}
                 [] OTHER -> r[n].inputs = {Value(i, p) : p \in Parents[n]}
TypeOK ==
    /\ owner \in {"live", "paused", "stopping"} /\ crashed \in BOOLEAN /\ repaired \in BOOLEAN
    /\ DOMAIN row = Nodes /\ spent \in [Nodes -> 0..MaxSteps]
    /\ \A n \in Nodes :
        /\ row[n].attempt \in 0..spent[n]
        /\ row[n].state \in {"pending","running","unknown","limit"} \cup Bad
                             \cup (IF n = "decide" THEN Choices ELSE {"ok"})
        /\ row[n].state \in Success \cup {"running", "unknown", "failed"} =>
              row[n].attempt > 0
Safety ==
    /\ TypeOK /\ WithinLoop /\ WithinBudget /\ FreshInputs
    /\ Cardinality(At("running") \cup At("unknown")) <= 2
    /\ At("unknown") # {} => owner = "paused"
    /\ owner = "paused" => At("running") = {}
    /\ owner = "stopping" => Ready(row) = {}
    /\ \A n \in At("limit") : spent[n] = MaxSteps
    /\ Quiet => Exhausted \/ row.decide.state = "none" \/ row.publish.state = "ok"
                \/ (\E n \in Nodes : row[n].state \in Bad \cup {"limit"})

\* Inspect the same occurrence even when the next row is already active.
Stable ==
    /\ \A i \in 1..Len(past) : journal'[i] = past[i]
    /\ \A n \in Nodes : row[n].state \in Success \cup {"limit"} =>
          journal'[round][n] = row[n]
    /\ \A n \in Nodes : journal'[round][n].attempt # row[n].attempt =>
        /\ owner = "live" /\ row[n].state = "pending"
        /\ journal'[round][n].attempt = row[n].attempt + 1
        /\ journal'[round][n].state = "running"
    /\ \A n \in At("unknown") :
          journal'[round][n].state \in {"unknown", "failed"} \cup Success
    /\ At("unknown") # {} => owner' = "paused"
    /\ \A n \in Nodes : row[n].state \in Bad /\ row'[n].state = "pending" =>
          Quiet /\ ~repaired /\ repaired'
NoReplay == [][Stable]_vars
=============================================================================
