---------------------------- MODULE Barrier ----------------------------
EXTENDS Naturals, FiniteSets

\* A producer is still waiting for a slow input. Its consumer is excluded
\* by a different arm. The selected branch can already feed the Join.
\* Timing of the input is abstracted by when Start(r) becomes scheduled.
CONSTANTS Limit, WaitForBody
Rounds == 1..2
VARIABLES work, joined, closed
vars == <<work, joined, closed>>
Init == /\ work = [r \in Rounds |-> "pending"]
        /\ joined = {}
        /\ closed = [r \in Rounds |-> "open"]
EnabledRound(r) == r = 1 \/ closed[1] = "again"
Started == {r \in Rounds : work[r] \in {"running","ok","failed"}}
Settled(r) == work[r] \in {"ok","limited","failed"}

Start(r) ==
    /\ EnabledRound(r)
    /\ work[r] = "pending"
    /\ work' = [work EXCEPT ![r] =
         IF Cardinality(Started) < Limit THEN "running" ELSE "limited"]
    /\ UNCHANGED <<joined, closed>>
Finish(r) ==
    /\ work[r] = "running"
    /\ \E result \in {"ok","failed"} : work' = [work EXCEPT ![r] = result]
    /\ UNCHANGED <<joined, closed>>
Join(r) ==
    /\ EnabledRound(r)
    /\ r \notin joined
    /\ joined' = joined \cup {r}
    /\ UNCHANGED <<work, closed>>
Close(r) ==
    /\ closed[r] = "open"
    /\ r \in joined
    /\ WaitForBody => Settled(r)
    /\ closed' = [closed EXCEPT ![r] =
        IF work[r] \in {"limited","failed"} THEN "blocked"
        ELSE IF r = 1 THEN "again" ELSE "exit"]
    /\ UNCHANGED <<work, joined>>
Advance == \E r \in Rounds : Start(r) \/ Finish(r) \/ Join(r) \/ Close(r)
Done == \A r \in Rounds : EnabledRound(r) => (Settled(r) /\ closed[r] # "open")
Next == Advance \/ (Done /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Advance)

EarlierStartWins == 2 \in Started => 1 \in Started
BarrierSafety ==
    /\ EarlierStartWins
    /\ Cardinality(Started) <= Limit
    /\ \A r \in Rounds : closed[r] \in {"again", "exit"} => work[r] = "ok"
    /\ closed[2] = "exit" => Limit = 2
Progress == <>Done
=============================================================================
