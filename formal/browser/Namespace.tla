---------------------------- MODULE Namespace ----------------------------
CONSTANT Bug
ASSUME Bug \in {"none", "split", "early"}

\* A single complete file can occupy either name or be absent. A New
\* after Delete uses the already file-synced publication in formal/save.
Names == {"A", "B"}
Bindings == {{"A"}, {"B"}, {}}
VARIABLES phase, visible, disk, allowed
vars == <<phase, visible, disk, allowed>>

Init ==
    /\ visible = {"A"} /\ disk = visible /\ allowed = {visible}
    /\ phase = "idle"

\* A rename toggles names. With independent persistence the source
\* unlink can reach storage first, or the destination can appear twice.
Publish ==
    /\ phase = "idle"
    /\ visible' \in Bindings \ {visible}
    /\ allowed' = allowed \cup {visible'}
    /\ IF visible # {} /\ visible' # {}
       THEN /\ phase' = "moved"
            /\ disk' \in (IF Bug = "split" THEN SUBSET Names ELSE {disk, visible'})
       ELSE /\ phase' = "one parent"
            /\ disk' \in {disk, visible'}

\* Only credit durability once all required parent syncs have succeeded.
\* One parent for unlink/create. A two-parent move syncs destination first.
SyncTarget ==
    /\ phase = "moved" /\ phase' = "one parent"
    /\ UNCHANGED <<visible, disk, allowed>>

SyncLast ==
    /\ phase = "one parent" /\ phase' = "synced"
    /\ disk' = visible
    /\ UNCHANGED <<visible, allowed>>

Acknowledge ==
    /\ phase = "synced" \/ (Bug = "early" /\ phase = "one parent")
    /\ phase' = "idle" /\ allowed' = {visible}
    /\ UNCHANGED <<visible, disk>>

\* A sync failure or process exit returns control without a durability
\* promise. Another operation can follow, including a reverse rename.
Interrupted ==
    /\ phase \in {"moved", "one parent", "synced"}
    /\ phase' = "idle"
    /\ UNCHANGED <<visible, disk, allowed>>

PowerLoss ==
    /\ phase' = "idle" /\ visible' = disk
    /\ UNCHANGED <<disk, allowed>>

Next == Publish \/ SyncTarget \/ SyncLast \/ Acknowledge \/ Interrupted \/ PowerLoss

OneName == visible \in Bindings
Recoverable == visible \in allowed
=========================================================================
