--------------------------- MODULE ReviewEvidence ---------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Bug
ASSUME Bug \in {"none", "preview", "claim", "revision", "permit", "unlock",
                "automatic", "untyped", "repeat", "peer"}

Typed == {"resolve", "resolveUndo"}
Actions == Typed \cup {"retry", "resume", "rollback", "fresh"}
\* A stopped restore can change one field without changing the revision.
Fields == {"header", "workflow", "inputs", "kept", "state", "undo"}
Editing == {"loaded", "review", "typing"}
Waiting == {"sent", "stopping"}
Finished == {"cancelled", "refused", "done", "repeat", "peer"}

\* One loaded image and exact target per trace. "same" also represents
\* restored identical evidence. "new" is an intervening owner commit.
VARIABLES op, phase, image, permitted, consent, writes
vars == <<op, phase, image, permitted, consent, writes>>
Init ==
    /\ op \in Actions /\ phase = "loaded" /\ image = "same"
    /\ permitted = TRUE /\ consent = "none" /\ writes = 0

Open == phase \in Editing \cup Waiting
Advance ==
    /\ Open /\ image = "same" /\ image' = "new"
    /\ UNCHANGED <<op, phase, permitted, consent, writes>>
Replace ==
    /\ Open \/ (Bug = "unlock" /\ phase = "owner")
    /\ image = "same" /\ image' \in Fields
    /\ UNCHANGED <<op, phase, permitted, consent, writes>>
Restore ==
    /\ Open \/ phase = "done"
    /\ image # "same" /\ image' = "same"
    /\ UNCHANGED <<op, phase, permitted, consent, writes>>
Disallow ==
    /\ Open /\ permitted /\ permitted' = FALSE
    /\ UNCHANGED <<op, phase, image, consent, writes>>

Preview ==
    /\ phase = "loaded"
    /\ phase' = IF permitted /\ (image = "same" \/ (Bug = "preview" /\ image \in Fields))
                THEN "review" ELSE "refused"
    /\ UNCHANGED <<op, image, permitted, consent, writes>>
Apply ==
    /\ phase = "review"
    /\ phase' = IF op \in Typed /\ Bug # "untyped" THEN "typing" ELSE "sent"
    /\ consent' = "apply"
    /\ UNCHANGED <<op, image, permitted, writes>>
Confirm ==
    /\ phase = "typing" /\ phase' = "sent" /\ consent' = "typed"
    /\ UNCHANGED <<op, image, permitted, writes>>
Automatic ==
    /\ Bug = "automatic" /\ phase = "review" /\ phase' = "sent"
    /\ UNCHANGED <<op, image, permitted, consent, writes>>
Cancel ==
    /\ phase \in Editing /\ phase' = "cancelled"
    /\ UNCHANGED <<op, image, permitted, consent, writes>>
Stop ==
    /\ phase = "sent" /\ op \notin Typed /\ phase' = "stopping"
    /\ UNCHANGED <<op, image, permitted, consent, writes>>

\* A worker must use the same evidence *under* the owner lock. Stopping
\* a dispatched worker can race the first journal mutation.
Claim ==
    /\ phase \in Waiting
    /\ LET matches == image = "same" \/ (Bug = "claim" /\ image \in Fields)
                                    \/ (Bug = "revision" /\ image = "new")
       IN phase' = IF matches /\ (permitted \/ Bug = "permit")
                   THEN "owner" ELSE "refused"
    /\ UNCHANGED <<op, image, permitted, consent, writes>>
Refuse ==
    /\ phase \in Waiting \cup {"owner"} /\ phase' = "refused"
    /\ UNCHANGED <<op, image, permitted, consent, writes>>
After == IF op = "fresh" THEN "same" ELSE "new"
Commit ==
    /\ phase = "owner" /\ phase' = "done" /\ image' = After /\ writes' = 1
    /\ UNCHANGED <<op, permitted, consent>>

\* One extra Apply gesture on the same decision, or a different editor
\* with its own explicit approval of the original image and target.
Again(who) ==
    /\ phase = "done" /\ phase' = who
    /\ LET authorized == who = "peer" \/ Bug = "repeat"
           valid == image = "same" \/ Bug = "peer"
           accept == authorized /\ valid
       IN /\ writes' = IF accept THEN writes + 1 ELSE writes
          /\ image' = IF accept THEN After ELSE image
    /\ UNCHANGED <<op, permitted, consent>>

Key == op \o "/" \o phase \o "/" \o image \o (IF permitted THEN "+" ELSE "-")
       \o "/" \o consent \o "/" \o ToString(writes)
Emit(event) == IF Bug = "none" THEN PrintT(<<Key, event, Key'>>) ELSE TRUE
Progress ==
    \/ Preview /\ Emit("preview")
    \/ Apply /\ Emit("apply")
    \/ Confirm /\ Emit("confirm")
    \/ Cancel /\ Emit("cancel")
    \/ Claim /\ Emit("claim")
    \/ Refuse /\ Emit("refuse")
    \/ Commit /\ Emit("commit")
Next ==
    \/ Progress
    \/ Advance /\ Emit("advance")
    \/ Replace /\ Emit("replace")
    \/ Restore /\ Emit("restore")
    \/ Disallow /\ Emit("disallow")
    \/ Stop /\ Emit("stop")
    \/ Again("repeat") /\ Emit("repeat")
    \/ Again("peer") /\ Emit("peer")
    \/ Automatic
    \/ phase \in Finished /\ UNCHANGED vars

Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[] (phase \in Finished)
CurrentPreview == [][phase = "loaded" /\ phase' = "review" => image = "same" /\ permitted]_vars
CurrentClaim == phase = "owner" => image = "same" /\ permitted
Explicit == phase \in Waiting => consent = IF op \in Typed THEN "typed" ELSE "apply"
NoWrite == phase \notin {"done", "peer", "repeat"} => writes = 0
Consumed == phase = "repeat" => writes = 1
CurrentPeer == [][phase = "done" /\ writes' > writes => image = "same"]_vars
\* Deliberately too strong if the whole stopped journal can roll back.
OnceAcrossRestores == op # "fresh" => writes <= 1
=============================================================================
