------------------------------ MODULE Guard --------------------------------
EXTENDS Sequences, TLC

CONSTANT Bug
Fields == {"workspace", "source", "bytes"}
ASSUME Bug \in Fields \cup {"none", "consent", "selector", "cancel",
                           "rearm", "reread", "launch", "reader"}

\* One event, one operator-selected action and limits. The event is assumed
\* authenticated and due. The writer can wait before checking the source.
VARIABLES ticket, phase, current, stop, snapshot, watching
vars == <<ticket, phase, current, stop, snapshot, watching>>
Racing == {"waiting", "probed", "checked", "pending"}
Finished == {"refused", "dispatch", "stopped"}
Init ==
    /\ ticket \in {"approved", "missing", "wrongTrigger"}
    /\ phase = "waiting" /\ current = "original"
    /\ stop = FALSE /\ snapshot = "none" /\ watching = TRUE

Change ==
    /\ phase \in Racing /\ current = "original"
    /\ current' \in Fields
    /\ UNCHANGED <<ticket, phase, stop, snapshot, watching>>
Cancel ==
    /\ phase \in Racing /\ ~stop /\ stop' = TRUE
    /\ UNCHANGED <<ticket, phase, current, snapshot, watching>>

\* An inherited PTY can hang up without a signal. Once the writer is
\* held, sample the reader independently of the later selection check.
Disconnect ==
    /\ phase \in Racing /\ watching /\ watching' = FALSE
    /\ UNCHANGED <<ticket, phase, current, stop, snapshot>>
Probe ==
    /\ phase = "waiting"
    /\ phase' = IF watching \/ Bug = "reader" THEN "probed" ELSE "refused"
    /\ UNCHANGED <<ticket, current, stop, snapshot, watching>>

\* Last decision with the SQLite writer held. A change after this check
\* cannot substitute a different workflow into the provisional INSERT.
Check ==
    /\ phase = "probed"
    /\ phase' = IF ticket = "missing" /\ Bug # "consent" THEN "refused"
                ELSE IF ticket = "wrongTrigger" /\ Bug # "selector" THEN "refused"
                ELSE IF current # "original" /\ Bug # current THEN "disarmed"
                ELSE IF stop /\ Bug # "cancel" THEN "refused"
                ELSE "checked"
    /\ UNCHANGED <<ticket, current, stop, snapshot, watching>>
Restore ==
    /\ phase = "disarmed" /\ phase' = "restored" /\ current' = "original"
    /\ UNCHANGED <<ticket, stop, snapshot, watching>>
Redeliver ==
    /\ phase = "restored" /\ phase' = IF Bug = "rearm" THEN "checked" ELSE "refused"
    /\ UNCHANGED <<ticket, current, stop, snapshot, watching>>
Abort ==
    /\ phase = "checked" /\ phase' = "refused"
    /\ UNCHANGED <<ticket, current, stop, snapshot, watching>>
Commit ==
    /\ phase = "checked" /\ phase' = "pending"
    /\ snapshot' = IF Bug = "reread" THEN current ELSE "original"
    /\ UNCHANGED <<ticket, current, stop, watching>>
Dispatch ==
    /\ phase = "pending"
    /\ phase' = IF stop /\ Bug # "launch" THEN "stopped" ELSE "dispatch"
    /\ UNCHANGED <<ticket, current, stop, snapshot, watching>>

Key == ticket \o "/" \o phase \o "/" \o current \o (IF stop THEN "-" ELSE "+") \o snapshot
       \o (IF watching THEN "/live" ELSE "/gone")
Emit(event) == IF Bug = "none" THEN PrintT(<<Key, event, Key'>>) ELSE TRUE
Progress ==
    \/ Probe /\ Emit("probe")
    \/ Check /\ Emit("check")
    \/ Abort /\ Emit("abort")
    \/ Commit /\ Emit("commit")
    \/ Dispatch /\ Emit("dispatch")
Next ==
    \/ Progress
    \/ Change /\ Emit("change")
    \/ Cancel /\ Emit("cancel")
    \/ Disconnect /\ Emit("disconnect")
    \/ Restore /\ Emit("restore")
    \/ Redeliver /\ Emit("redeliver")
    \/ phase \in Finished \cup {"disarmed", "restored"} /\ UNCHANGED vars

Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[] (phase \in Finished \cup {"disarmed", "restored"})
Authorized == phase = "checked" => ticket = "approved"
Current == [][phase' = "checked" /\ phase # "checked" =>
              phase = "probed" /\ current = "original" /\ ~stop]_vars
Observed == [][phase = "waiting" /\ phase' = "probed" => watching]_vars
Frozen == snapshot \in {"none", "original"}
Stopped == phase = "dispatch" => ~stop
\* This stronger claim is false. The last check precedes the actual commit.
NoLateCommit == [][phase = "checked" /\ phase' = "pending" => ~stop]_vars
\* Also false. Even the last source check can be overtaken by a hangup.
StillWatching == [][phase = "probed" /\ phase' = "checked" => watching]_vars
=============================================================================
