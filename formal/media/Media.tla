------------------------------ MODULE Media ------------------------------
CONSTANT Bug
Flushes == {"file", "name", "parent"}
Active == {"copied", "synced", "published", "flushed"}
Images == {"absent", "old", "A", "B"}
ASSUME Bug \in Flushes \cup {"none", "reuse", "delete", "retry", "direct",
                             "gap", "race", "data", "directory", "replay"}

\* A is yesterday's input. B is today's input and the competing run's image.
VARIABLES snapshot, pending, blob, writer, temp, replace, visible, disk, allowed
media == <<snapshot, pending, blob>>
attempt == <<writer, temp>>
path == <<replace, visible, disk, allowed>>
vars == <<media, attempt, path>>

Init ==
    /\ snapshot = "private" /\ pending = Flushes /\ blob = "A"
    /\ writer = "ready" /\ temp = "empty"
    /\ replace \in BOOLEAN /\ visible \in {"absent", "old"}
    /\ disk = visible /\ allowed = {visible}

\* Private bytes already streamed. Leave each flush independently outstanding
\* so the check depends on all three, even when another flush succeeded.
SyncMedia ==
    /\ snapshot = "private"
    /\ \E f \in pending : pending' = pending \ {f}
    /\ UNCHANGED <<snapshot, blob, attempt, path>>

Commit ==
    /\ snapshot = "private" /\ pending \ {Bug} = {}
    /\ snapshot' = "live"
    /\ UNCHANGED <<pending, blob, attempt, path>>

Forget ==
    /\ snapshot = "live" /\ writer \notin Active \cup {"unknown"}
    /\ snapshot' = "forgotten"
    /\ UNCHANGED <<pending, blob, attempt, path>>

Remove ==
    /\ snapshot = "forgotten" \/ (Bug = "delete" /\ snapshot = "live")
    /\ blob' = "absent"
    /\ UNCHANGED <<snapshot, pending, attempt, path>>

\* Another run can publish B at any boundary. Its own snapshot must have
\* a separate name. Fold its successful destination sync into the same step.
Peer ==
    /\ visible' = "B" /\ disk' = "B" /\ allowed' = {"B"}
    /\ blob' = IF Bug = "reuse" /\ snapshot = "live" THEN "B" ELSE blob
    /\ UNCHANGED <<snapshot, pending, attempt, replace>>

\* Intent and copying into a private file. A retry may follow a source edit.
Start ==
    /\ snapshot = "live" /\ (replace \/ visible = "absent")
    /\ writer \in {"ready", "failed"}
       \/ (Bug = "replay" /\ writer = "unknown" /\ visible = "A")
    /\ writer' = "copied"
    /\ temp' = IF Bug = "retry" /\ writer = "failed" THEN "B" ELSE blob
    /\ visible' = CASE Bug = "direct" -> "partial"
                     [] Bug = "gap" -> "absent"
                     [] OTHER -> visible
    /\ UNCHANGED <<media, replace, disk, allowed>>

SyncFile ==
    /\ writer = "copied" /\ writer' = "synced"
    /\ UNCHANGED <<media, temp, path>>

\* disk tracks one possible recovery image, allowed tracks what an observer
\* may see since the last acknowledgement, independently of actual flushes.
Publish ==
    /\ writer = "synced" \/ (Bug = "data" /\ writer = "copied")
    /\ replace \/ visible = "absent" \/ Bug = "race"
    /\ writer' = "published" /\ visible' = temp
    /\ disk' \in (IF writer = "synced" THEN {disk, temp} ELSE {disk, temp, "torn"})
    /\ allowed' = allowed \cup {temp}
    /\ UNCHANGED <<media, temp, replace>>

SyncDirectory ==
    /\ writer = "published" /\ writer' = "flushed" /\ disk' = visible
    /\ UNCHANGED <<media, temp, replace, visible, allowed>>

Acknowledge ==
    /\ writer = "flushed" \/ (Bug = "directory" /\ writer = "published")
    /\ writer' = "success" /\ allowed' = {visible}
    /\ UNCHANGED <<media, temp, replace, visible, disk>>

\* A failed directory sync leaves publication visible. Resolving an abandoned
\* intent as failed is an explicit operator action before a separate retry.
Fail ==
    /\ writer \in {"copied", "synced", "published"}
    /\ writer' = "failed" /\ UNCHANGED <<media, temp, path>>

Resolve ==
    /\ writer = "unknown" /\ writer' = "failed"
    /\ UNCHANGED <<media, temp, path>>

\* Before a descriptor commit, discard the private attempt and fold a new
\* capture into recovery. After commit, never reconstruct from the source.
Crash ==
    /\ visible' = disk
    /\ writer' = IF writer \in Active THEN "unknown" ELSE writer
    /\ pending' = IF snapshot = "private" THEN Flushes ELSE pending
    /\ blob' \in ({blob}
          \cup (IF snapshot = "live" /\ "file" \in pending THEN {"torn"} ELSE {})
          \cup (IF snapshot = "live" /\ pending \cap {"name","parent"} # {}
                THEN {"absent"} ELSE {}))
    /\ UNCHANGED <<snapshot, temp, replace, disk, allowed>>

Next == SyncMedia \/ Commit \/ Forget \/ Remove \/ Peer \/ Start \/ SyncFile
        \/ Publish \/ SyncDirectory \/ Acknowledge \/ Fail \/ Resolve \/ Crash

TypeOK ==
    /\ snapshot \in {"private", "live", "forgotten"} /\ pending \subseteq Flushes
    /\ blob \in {"A", "absent"} /\ temp \in {"empty", "A"}
    /\ writer \in Active \cup {"ready", "failed", "unknown", "success"}
    /\ replace \in BOOLEAN /\ disk \in Images /\ allowed \subseteq Images
Synced == snapshot = "live" => pending = {}
Intact == snapshot = "live" => blob = "A"
Retained == writer \in Active => temp = "A"
Complete == visible \in Images
Durable == visible \in allowed
NoGap == [][(visible # "absent" /\ visible' = "absent") => Crash]_vars
NoClobber == [][(~replace /\ Publish) => visible = "absent"]_vars
NoReplay == [][
    /\ (writer \in Active /\ Crash) => writer' = "unknown"
    /\ writer = "unknown" => writer' \in {"unknown", "failed"}
]_vars
=========================================================================
