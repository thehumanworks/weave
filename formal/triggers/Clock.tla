------------------------------ MODULE Clock --------------------------------
EXTENDS Integers, FiniteSets, Sequences, TLC

CONSTANT Bug
ASSUME Bug \in {"none", "startup", "rewind", "unmatched", "backfill",
                "busy", "conflict", "stale", "old", "early", "charge", "limit",
                "prePin", "preCheck", "split"}

\* Integer Unix seconds. The next hour completes the three dates in
\* the ready event even at the last observation in this model.
Seconds == {-61, -60, -1, 0, 59, 60, 119, 120, 179, 180, 239}
Utc(s) == s \div 60
Matches == {-1, 0, 2, 3}
Calendar == Matches \cup {59, 60, 62}
NextAfter(m) == CHOOSE n \in Calendar :
    n > m /\ \A candidate \in Calendar : candidate > m => candidate >= n
Preview(m) ==
    LET first == NextAfter(m)
        second == NextAfter(first)
    IN <<first, second, NextAfter(second)>>
Limit == 2
Unset == -3

\* Before activation, observed records the external wall clock. The
\* successful journal wait and final check may span a minute boundary.
VARIABLES phase, observed, high, count, admitted, started, advertised
vars == <<phase, observed, high, count, admitted, started, advertised>>
Preparing == phase \in {"pinning", "checking", "verified", "sampled"}
Polling == ~Preparing /\ phase # "waiting"
Init ==
    /\ phase = "pinning" /\ observed \in Seconds
    /\ high = IF Bug = "prePin" THEN Utc(observed) ELSE Unset
    /\ started = Unset /\ advertised = <<>>
    /\ count = 0 /\ admitted = {}

Pin(s) ==
    /\ phase = "pinning" /\ phase' = "checking" /\ observed' = s
    /\ high' = IF Bug = "preCheck" THEN Utc(s) ELSE high
    /\ UNCHANGED <<started, advertised, count, admitted>>
Verify ==
    /\ phase = "checking" /\ phase' = "verified"
    /\ UNCHANGED <<observed, high, started, advertised, count, admitted>>
Sample(s) ==
    /\ phase = "verified" /\ phase' = "sampled" /\ observed' = s
    /\ started' = Utc(s)
    /\ high' = IF high = Unset THEN Utc(s) ELSE high
    /\ UNCHANGED <<advertised, count, admitted>>
Ready(s) ==
    /\ phase = "sampled" /\ phase' = "start" /\ observed' = s
    /\ advertised' = Preview(IF Bug \in {"prePin", "split"} THEN Utc(s) ELSE high)
    /\ UNCHANGED <<started, high, count, admitted>>

Poll(s) ==
    /\ Polling /\ (count < Limit \/ Bug = "limit")
    /\ observed' = s
    /\ LET m == Utc(s)
           due == m > high /\ m \in Matches
           missed == {k \in Matches : high < k /\ k < m}
       IN /\ high' = CASE Bug = "rewind" -> m
                       [] Bug = "unmatched" /\ ~due -> high
                       [] Bug = "backfill" /\ missed # {} -> CHOOSE k \in missed : TRUE
                       [] OTHER -> IF m > high THEN m ELSE high
          /\ phase' = IF due \/ (Bug = "startup" /\ phase = "start" /\ m = high /\ m \in Matches)
                            \/ (Bug = "backfill" /\ missed # {})
                      THEN "waiting" ELSE "idle"
    /\ UNCHANGED <<count, admitted, started, advertised>>

\* A refusal consumes the opportunity. Even the same wall-clock minute
\* cannot be tried again by this ticker. No refusal consumes a run credit.
Result(outcome, s) ==
    /\ phase = "waiting" /\ phase' = outcome /\ observed' = s
    /\ high' = IF Bug = outcome THEN high - 1 ELSE high
    /\ count' = IF outcome = "admit" \/ Bug = "charge" THEN count + 1 ELSE count
    /\ admitted' = IF outcome = "admit" THEN admitted \cup {high} ELSE admitted
    /\ UNCHANGED <<started, advertised>>

\* An uncontested writer samples again just before committing. A late
\* change after this decision can still race the physical commit.
AtWriter(s) ==
    LET fresh == Utc(s) = high \/ (Bug = "old" /\ Utc(s) > high)
                              \/ (Bug = "early" /\ Utc(s) < high)
    IN Result(IF fresh THEN "admit" ELSE "stale", s)

Tag(k) == IF k \in admitted THEN ToString(k) ELSE "-"
Key == phase \o "/" \o ToString(observed) \o "/" \o ToString(high) \o "/"
       \o ToString(count) \o "/" \o Tag(-1) \o Tag(0) \o Tag(2) \o Tag(3)
       \o "/" \o ToString(started) \o "/" \o ToString(advertised)
Emit(name) == IF Bug = "none" THEN PrintT(<<Key, name, Key'>>) ELSE TRUE
Prepare ==
    \/ \E s \in Seconds : Pin(s) /\ Emit("pin")
    \/ Verify /\ Emit("verify")
    \/ \E s \in Seconds : Sample(s) /\ Emit("sample")
    \/ \E s \in Seconds : Ready(s) /\ Emit("ready")
Decide ==
    \/ \E result \in {"busy", "conflict"} : Result(result, observed) /\ Emit(result)
    \/ \E s \in Seconds : AtWriter(s) /\ Emit("writer")
Next ==
    \/ Prepare
    \/ \E s \in Seconds : Poll(s) /\ Emit("poll")
    \/ Decide
    \/ count = Limit /\ UNCHANGED vars

\* No inference that time advances, a source is free or a commit succeeds.
Unfair == Init /\ [][Next]_vars
Spec == Unfair /\ WF_vars(Prepare) /\ WF_vars(Decide)
Starts == <> (phase = "start")
Settles == phase = "waiting" ~> phase # "waiting"
Advance == \E s \in Seconds : Utc(s) > high /\ Poll(s)
End == WF_vars(Advance) => <> (count = Limit \/ (high = 3 /\ Polling))

PostCheck == Preparing => high = IF phase = "sampled" THEN started ELSE Unset
Aligned == phase = "start" => high = started /\ advertised = Preview(high)
AfterStart == \A m \in admitted : m > started
Visible == \A m \in admitted :
    m > advertised[3] \/ \E i \in 1..3 : m = advertised[i]
Watermark == [][Polling =>
                high' = IF Utc(observed') > high THEN Utc(observed') ELSE high]_vars
Opportunity == [][Polling =>
    (phase' = "waiting" <=> (Utc(observed') > high /\ Utc(observed') \in Matches))
    /\ (phase' = "waiting" => high' = Utc(observed'))]_vars
Consumed == [][phase = "waiting" => phase' # "waiting" /\ high' = high]_vars
Fresh == phase = "admit" => Utc(observed) = high
Charged == count = Cardinality(admitted)
Bound == count <= Limit

\* Reproduce a one-second boundary in each direction for the startup
\* counterexamples. The positive check has no state constraint.
ForwardInit == Init /\ observed = -1
ForwardNext ==
    /\ Next
    /\ observed' = CASE phase' \in {"checking","verified"} /\ Bug \in {"preCheck","split"} -> -1
                    [] phase' = "sampled" /\ Bug = "split" -> -1
                    [] OTHER -> 0
BackwardInit == Init /\ observed = 0
BackwardNext == Next /\ observed' = IF Bug = "split" /\ Preparing' THEN 0 ELSE -1
=============================================================================
