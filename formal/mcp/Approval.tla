------------------------------ MODULE Approval ------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Bug
Common == {"action", "workspace", "target", "snapshot"}
Fields(op) == Common \cup CASE op = "edit" -> {"base"}
                           [] op = "retry" -> {"revision"}
                           [] OTHER -> {}
ASSUME Bug \in Common \cup {"base", "revision", "none", "missing", "renewal",
                          "race", "late", "stale", "cancel", "replay"}

\* Two deliveries of one preview, possibly to different server instances.
\* Only the operator can introduce the third delivery with a fresh grant.
Clients == 1..3
GrantOf(i) == IF i = 3 THEN 2 ELSE 1
Issued == {"sent", "reply", "lost"}
Consumed == Issued \cup {"held", "stopped"}
Finished == {"dormant", "denied", "stopped", "reply", "lost"}
VARIABLES op, mismatch, grant, used, current, phase
vars == <<op, mismatch, grant, used, current, phase>>
fixed == <<op, mismatch>>

Init ==
    /\ op \in {"edit", "run", "retry"}
    /\ grant \in {0, 1}
    /\ mismatch \in IF grant = 0 THEN {"exact"} ELSE Fields(op) \cup {"exact"}
    /\ used = FALSE /\ current = TRUE
    /\ phase = <<"waiting", "waiting", "dormant">>

SetPhase(i, p) == phase' = [phase EXCEPT ![i] = p]
RightGrant(i) ==
    \/ grant = GrantOf(i)
    \/ Bug = "missing" /\ grant = 0
    \/ Bug = "renewal" /\ grant = 2 /\ GrantOf(i) = 1

\* Delivery 1 may substitute one field. Delivery 2 uses the exact preview.
Review(i) ==
    /\ phase[i] = "waiting"
    /\ LET matches == i # 1 \/ mismatch = "exact" \/ mismatch = Bug
       IN SetPhase(i, IF matches /\ current /\ RightGrant(i) /\ ~used
                      THEN "checked" ELSE "denied")
    /\ UNCHANGED <<fixed, grant, used, current>>

\* Atomic and durable before dispatch. A stale request cannot take a
\* replacement grant, even for byte-identical work.
Claim(i) ==
    /\ phase[i] = "checked"
    /\ IF RightGrant(i) /\ (~used \/ Bug = "race")
       THEN SetPhase(i, "held") /\ used' = (Bug # "late")
       ELSE SetPhase(i, "denied") /\ UNCHANGED used
    /\ UNCHANGED <<fixed, grant, current>>

\* Abstract the document compare-and-replace or the first journal admission.
\* Admission.tla separates the snapshot check, stop check and SQL commit.
\* A plain run leaves its source file intact.
Dispatch(i) ==
    /\ phase[i] = "held" \/ (Bug = "cancel" /\ phase[i] = "stopped")
    /\ IF current \/ Bug = "stale"
       THEN SetPhase(i, "sent") /\ current' = (current /\ op = "run")
       ELSE SetPhase(i, "stopped") /\ UNCHANGED current
    /\ UNCHANGED <<fixed, grant, used>>

\* Cancellation or crash before dispatch. A consumed grant stays consumed.
Stop(i) ==
    /\ phase[i] \in {"waiting", "checked", "held"}
    /\ SetPhase(i, IF phase[i] = "held" THEN "stopped" ELSE "denied")
    /\ UNCHANGED <<fixed, grant, used, current>>

\* Cancellation after dispatch, owner death or a lost reply are uncertain.
Finish(i, result) ==
    /\ phase[i] = "sent" /\ SetPhase(i, result)
    /\ used' = IF Bug = "replay" /\ result = "lost" THEN FALSE ELSE used
    /\ UNCHANGED <<fixed, grant, current>>

Change ==
    /\ current /\ current' = FALSE
    /\ UNCHANGED <<fixed, grant, used, phase>>

Renew ==
    /\ op = "run" /\ current /\ grant = 1 /\ used
    /\ \E i \in 1..2 : phase[i] \in {"stopped", "reply", "lost"}
    /\ grant' = 2 /\ used' = FALSE /\ SetPhase(3, "waiting")
    /\ UNCHANGED <<fixed, current>>

\* Compare every non-idle edge with the independent history-based oracle.
Key == op \o "/" \o mismatch \o "/" \o ToString(grant)
       \o (IF used THEN "+" ELSE "-") \o (IF current THEN "=" ELSE "!")
       \o "/" \o phase[1] \o "/" \o phase[2] \o "/" \o phase[3]
Emit(event) == IF Bug = "none" THEN PrintT(<<Key, event, Key'>>) ELSE TRUE
Progress ==
    \E i \in Clients :
        \/ Review(i) /\ Emit("review")
        \/ Claim(i) /\ Emit("claim")
        \/ Dispatch(i) /\ Emit("dispatch")
        \/ Finish(i, "reply") /\ Emit("reply")
Quiet == \A i \in Clients : phase[i] \in Finished
Next ==
    \/ Progress
    \/ Change /\ Emit("change")
    \/ Renew /\ Emit("renew")
    \/ \E i \in Clients : (Stop(i) /\ Emit("stop")) \/ (Finish(i, "lost") /\ Emit("lost"))
    \/ Quiet /\ UNCHANGED vars

Unfair == Init /\ [][Next]_vars
Spec == Unfair /\ WF_vars(Progress)
Settles == <>[]Quiet
TypeOK ==
    /\ grant \in 0..2 /\ used \in BOOLEAN /\ current \in BOOLEAN
    /\ phase \in [Clients -> Finished \cup {"waiting", "checked", "held", "sent"}]
    /\ (grant = 2) = (phase[3] # "dormant")
Bound == phase[1] \in Consumed => mismatch = "exact"
Durable == \A i \in Clients : phase[i] \in Consumed =>
    grant > GrantOf(i) \/ (grant = GrantOf(i) /\ used)
Once == ~(phase[1] \in Issued /\ phase[2] \in Issued)
Entering(i, p) == phase[i] # p /\ phase'[i] = p
Authorized == [][\A i \in Clients : Entering(i, "held") => grant = GrantOf(i)]_vars
Exclusive == [][\A i \in Clients : Entering(i, "held") => ~used /\ used']_vars
Fresh == [][\A i \in Clients : Entering(i, "sent") => current]_vars
NoRestart == [][\A i \in Clients : Entering(i, "sent") => phase[i] = "held"]_vars
=============================================================================
