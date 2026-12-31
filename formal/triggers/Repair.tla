----------------------------- MODULE Repair ---------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Bug
Rows == {1, 2}
Held == {"running", "rolling_back", "interrupted", "rollback_interrupted"}
ASSUME Bug \in Held \cup {"none", "retry", "rollback", "hook", "resolve",
    "delivery", "fresh", "precheck", "receipts", "steal", "global", "pin", "rearm"}

\* A starts settled. B can be a distinct delivery or a Fresh replay of a
\* settled parent P. The original receipt must keep naming P after a replay.
VARIABLES scope, entry, row, pending, receipt, pin
vars == <<scope, entry, row, pending, receipt, pin>>
Init ==
    /\ scope \in {"shared", "apart"} /\ entry \in {"delivery", "fresh"}
    /\ row \in {<<s, "new">> : s \in {"failed", "rollback_failed"}}
    /\ pending = <<"idle", "idle">>
    /\ receipt = IF entry = "delivery" THEN "none" ELSE "parent"
    /\ pin = "selected"

Options(s) == CASE s = "new" -> {entry}
                [] s = "failed" -> {"retry", "rollback"}
                [] s = "rollback_failed" -> {"hook", "resolve"}
                [] OTHER -> {}
Target(op) == CASE op = "resolve" -> "rollback_interrupted"
                [] op \in {"hook", "rollback"} -> "rolling_back"
                [] OTHER -> "running"
Busy(i) == scope = "shared" /\ row[3-i] \in Held

\* Different run flocks can coexist. Checking before waiting for SQLite
\* alone cannot establish ownership when the two transactions race.
Request(i) ==
    /\ pending[i] = "idle" /\ (Bug = "precheck" => ~Busy(i))
    /\ i # 2 \/ pin # "disarmed"
    /\ \E op \in Options(row[i]) : pending' = [pending EXCEPT ![i] = op]
    /\ UNCHANGED <<scope, entry, row, receipt, pin>>

Available(i) ==
    LET other == 3-i
        skip == Bug \in {pending[i], row[other], "precheck"}
             \/ (Bug = "receipts" /\ other = 2 /\ receipt = "parent")
    IN skip \/ row[other] \notin Held \/ (scope = "apart" /\ Bug # "global")
Pinned(i) == pending[i] # "delivery" \/ pin = "selected"
          \/ (Bug = "pin" /\ pin = "changed") \/ (Bug = "rearm" /\ pin = "restored")

\* Writer-serialized decision after waiting, before publishing any intent.
\* Refusal rolls back all provisional writes. A new delivery consumes a
\* key. An explicit replay only creates another trigger-origin run.
Write(i) ==
    /\ pending[i] # "idle" /\ pending' = [pending EXCEPT ![i] = "idle"]
    /\ LET op == pending[i]
           ok == Available(i) /\ Pinned(i)
       IN /\ row' = IF ok THEN [row EXCEPT ![i] = Target(op)] ELSE row
          /\ receipt' = IF ok /\ (op = "delivery" \/ (op = "fresh" /\ Bug = "steal"))
                        THEN "second" ELSE receipt
          /\ pin' = IF op = "delivery" /\ pin = "changed" /\ ~ok THEN "disarmed" ELSE pin
    /\ UNCHANGED <<scope, entry>>

\* Active rows can finish, begin automatic rollback, or lose their owner.
\* Leaving an interruption requires an explicit eligible recovery decision.
Outcomes(s) ==
    CASE s = "running" -> {"failed", "rolling_back", "interrupted", "closed"}
      [] s = "rolling_back" -> {"rollback_failed", "rollback_interrupted", "closed"}
      [] s = "interrupted" -> {"failed", "running", "rolling_back", "closed"}
      [] s = "rollback_interrupted" -> {"rollback_failed", "rolling_back", "closed"}
      [] OTHER -> {}
Outcome(i) ==
    /\ \E s \in Outcomes(row[i]) : row' = [row EXCEPT ![i] = s]
    /\ UNCHANGED <<scope, entry, pending, receipt, pin>>

Change ==
    /\ pending[2] = "delivery" /\ pin = "selected" /\ pin' = "changed"
    /\ UNCHANGED <<scope, entry, row, pending, receipt>>
Restore ==
    /\ pin = "disarmed" /\ pin' = "restored"
    /\ UNCHANGED <<scope, entry, row, pending, receipt>>

Key == scope \o "/" \o entry \o "/" \o receipt \o "/" \o pin
    \o "/" \o row[1] \o "/" \o pending[1] \o "/" \o row[2] \o "/" \o pending[2]
Emit(name) == IF Bug = "none" THEN PrintT(<<Key, name, Key'>>) ELSE TRUE
Next ==
    \/ \E i \in Rows :
        \/ Request(i) /\ Emit("request" \o ToString(i))
        \/ Write(i) /\ Emit("write" \o ToString(i))
        \/ Outcome(i) /\ Emit("outcome" \o ToString(i))
    \/ Change /\ Emit("change")
    \/ Restore /\ Emit("restore")
    \/ pending = <<"idle", "idle">> /\ UNCHANGED vars

Spec == Init /\ [][Next]_vars /\ (\A i \in Rows : WF_vars(Write(i)))
Answered == \A i \in Rows : pending[i] # "idle" ~> pending[i] = "idle"
Serial == scope = "shared" => ~(row[1] \in Held /\ row[2] \in Held)
Provenance == receipt = IF entry = "fresh" THEN "parent"
                        ELSE IF row[2] = "new" THEN "none" ELSE "second"
Selected == row[2] # "new" => pin = "selected"
Permitted == [][\A i \in Rows :
    pending[i] # "idle" /\ pending'[i] = "idle" /\ ~Busy(i)
    /\ (pending[i] # "delivery" \/ pin = "selected") => row'[i] = Target(pending[i])]_vars
=============================================================================
