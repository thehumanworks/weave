------------------------------ MODULE Create -------------------------------
EXTENDS Naturals, Sequences, TLC
CONSTANT Bug
ASSUME Bug \in {"none", "sibling", "elsewhere", "excluded", "automatic", "skipCheck",
                "replace", "restoreGrant"}

\* One proposal for an absent, direct child in the reviewed workspace.
\* Delivery 1 chooses a server. Delivery 2 uses the matching pin.
\* "pinnedOnly" and "excluded" both target a non-JSON name. Only the
\* former has an explicit pin matching that name.
VARIABLES scope, grant, phase, target, wrote, removed
disk == <<target, wrote, removed>>
vars == <<scope, grant, phase, disk>>
local == {"directory", "pinned", "pinnedOnly"}
published == {"visible", "lost", "reply"}
consumed == published \cup {"held", "staged", "stopped"}
terminal == {"refused", "stopped", "lost", "reply"}
Init ==
    /\ scope \in local \cup {"sibling", "elsewhere", "excluded"}
    /\ grant \in {"pending", "approved"}
    /\ phase = <<"waiting", "waiting">>
    /\ target = "-" /\ wrote = FALSE /\ removed = FALSE

Advance(i, status) == phase' = [phase EXCEPT ![i] = status]
Review(i) ==
    /\ phase[i] = "waiting"
    /\ Advance(i, IF grant # "spent" /\ (i = 2 \/ scope \in local \/ scope = Bug)
                     /\ (target = "-" \/ Bug = "skipCheck")
                  THEN "ready" ELSE "refused")
    /\ UNCHANGED <<scope, grant, disk>>

\* A rival may occupy the name between the review and the claim. At this
\* cut a grant can be spent without ever changing a file.
Claim(i) ==
    /\ phase[i] = "ready"
    /\ IF grant = "approved" \/ (Bug = "automatic" /\ grant = "pending")
       THEN Advance(i, "held") /\ grant' = "spent"
       ELSE Advance(i, "refused") /\ UNCHANGED grant
    /\ UNCHANGED <<scope, disk>>
Stage(i) ==
    /\ phase[i] = "held"
    /\ Advance(i, IF target = "-" THEN "staged" ELSE "stopped")
    /\ UNCHANGED <<scope, grant, disk>>
Stop(i) ==
    /\ phase[i] \in {"held", "staged"} /\ Advance(i, "stopped")
    /\ UNCHANGED <<scope, grant, disk>>

\* A noncooperating writer can still win after the lock and comparison.
Publish(i) ==
    /\ phase[i] = "staged"
    /\ IF target = "-" \/ Bug = "replace"
       THEN Advance(i, "visible") /\ target' = "ours"
       ELSE Advance(i, "stopped") /\ UNCHANGED target
    /\ UNCHANGED <<scope, grant, wrote, removed>>
Finish(i, result) ==
    /\ phase[i] = "visible" /\ Advance(i, result)
    /\ grant' = IF result = "lost" /\ Bug = "restoreGrant" THEN "approved" ELSE grant
    /\ UNCHANGED <<scope, disk>>

Write ==
    /\ ~wrote /\ target = "-" /\ wrote' = TRUE /\ target' = "human"
    /\ UNCHANGED <<scope, grant, phase, removed>>
Remove ==
    /\ ~removed /\ target # "-" /\ removed' = TRUE /\ target' = "-"
    /\ UNCHANGED <<scope, grant, phase, wrote>>

Key == scope \o "/" \o grant \o "/" \o target
       \o (IF wrote THEN "w" ELSE "-") \o (IF removed THEN "r" ELSE "-")
       \o "/" \o phase[1] \o "/" \o phase[2]
Emit(event) == IF Bug = "none" THEN PrintT(<<Key, event, Key'>>) ELSE TRUE
Quiet == \A i \in 1..2 : phase[i] \in terminal
Progress ==
    \E i \in 1..2 :
        \/ Review(i) /\ Emit("review")
        \/ Claim(i) /\ Emit("claim")
        \/ Stage(i) /\ Emit("stage")
        \/ Publish(i) /\ Emit("publish")
        \/ Finish(i, "reply") /\ Emit("reply")
Next ==
    \/ Progress
    \/ Write /\ Emit("write")
    \/ Remove /\ Emit("remove")
    \/ \E i \in 1..2 : (Stop(i) /\ Emit("stop")) \/ (Finish(i, "lost") /\ Emit("lost"))
    \/ Quiet /\ UNCHANGED vars
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[]Quiet
Scoped == phase[1] \in consumed => scope \in local
Once == ~(phase[1] \in published /\ phase[2] \in published)
Entering(i, p) == phase[i] # p /\ phase'[i] = p
Authorized == [][\A i \in 1..2 : Entering(i, "held") => grant = "approved"]_vars
Absent == [][\A i \in 1..2 : Entering(i, "ready") => target = "-"]_vars
Preserved == [][\A i \in 1..2 : Entering(i, "visible") => target = "-"]_vars
=============================================================================
