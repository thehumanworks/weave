------------------------------- MODULE Copies -------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Bug
Objects == {"root", "directory", "file"}
ASSUME Bug \in Objects \cup {"none", "device", "inode", "approve_copy", "restore"}

\* Project onto one differing (device, inode) pair, holding the other
\* objects equal. This tests each check separately. An unsupported full
\* filesystem restore also recovers the old identity of every object.
Home == <<1, 1>>
Stores == 1..2
VARIABLES object, other, stage, rebound
fixed == <<object, other>>
vars == <<fixed, stage, rebound>>

Init ==
    /\ object \in Objects
    /\ other \in IF Bug = "restore" THEN {Home} ELSE {<<2, 1>>, <<1, 2>>}
    /\ stage = <<"pending", "empty">>
    /\ rebound = FALSE

Advance(i, value) == stage' = [stage EXCEPT ![i] = value]
Location(i) == IF i = 1 THEN Home ELSE other
Stamp(i) == IF i = 2 /\ rebound THEN other ELSE Home
Matches(i) ==
    \/ Bug = object
    \/ /\ Bug = "device" \/ Stamp(i)[1] = Location(i)[1]
       /\ Bug = "inode" \/ Stamp(i)[2] = Location(i)[2]

\* A copied file may also replace a spent record in the original directory.
\* In that case the second delivery follows the first dispatch.
Accessible(i) ==
    (Bug # "restore" /\ object # "file") \/ i = 1 \/ stage[1] = "sent"

Copy ==
    /\ stage[2] = "empty"
    /\ stage[1] \in IF Bug = "restore" THEN {"approved"} ELSE {"pending", "approved"}
    /\ Advance(2, stage[1])
    /\ UNCHANGED <<fixed, rebound>>

\* Approval re-reads a pending file, then publishes a new approved record in
\* the current store. Skipping this check would rebind a copied proposal.
Approve(i) ==
    /\ stage[i] = "pending" /\ Accessible(i)
    /\ IF Matches(i) \/ Bug = "approve_copy"
       THEN Advance(i, "approved") /\ rebound' = (rebound \/ i = 2)
       ELSE Advance(i, "denied") /\ UNCHANGED rebound
    /\ UNCHANGED fixed

Consume(i) ==
    /\ stage[i] = "approved" /\ Accessible(i)
    /\ Advance(i, IF Matches(i) THEN "held" ELSE "denied")
    /\ UNCHANGED <<fixed, rebound>>

Dispatch(i) ==
    /\ stage[i] = "held" /\ Advance(i, "sent")
    /\ UNCHANGED <<fixed, rebound>>

Key == object \o ToString(other[1]) \o ToString(other[2]) \o (IF rebound THEN "+" ELSE "-")
       \o "/" \o stage[1] \o "/" \o stage[2]
Emit(event) == IF Bug = "none" THEN PrintT(<<Key, event, Key'>>) ELSE TRUE
Progress == \E i \in Stores :
    \/ Consume(i) /\ Emit("consume")
    \/ Dispatch(i) /\ Emit("dispatch")
Quiet == \A i \in Stores : stage[i] \notin {"approved", "held"}
Next ==
    \/ Progress
    \/ Copy /\ Emit("copy")
    \/ \E i \in Stores : Approve(i) /\ Emit("approve")
    \/ Quiet /\ UNCHANGED vars

Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[]Quiet
Original == ~rebound /\ stage[2] \notin {"held", "sent"}
Once == stage # <<"sent", "sent">>
=============================================================================
