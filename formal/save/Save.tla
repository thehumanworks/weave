------------------------------ MODULE Save ------------------------------
CONSTANT Bug
ASSUME Bug \in {"none", "stale", "lock", "file", "directory", "retry"}

\* Each editor writes its own fixed bytes. "absent" is Document::create.
Writers == {"A", "B"}
Initial == {"old", "absent"}
Images == Initial \cup Writers
Idle == [w \in Writers |-> "idle"]
Published == {"published", "unflushed data"}

\* disk is one possible image after power loss. allowed is an observer,
\* independent of disk, tracking every publication since the last success.
VARIABLES phase, base, visible, disk, allowed
vars == <<phase, base, visible, disk, allowed>>

Init ==
    /\ visible \in Initial /\ disk = visible /\ allowed = {visible}
    /\ phase = Idle /\ base = [w \in Writers |-> visible]

Reload(w) ==
    /\ phase[w] = "idle" /\ base[w] # visible
    /\ base' = [base EXCEPT ![w] = visible]
    /\ UNCHANGED <<phase, visible, disk, allowed>>

\* Each non-idle editor holds the parent lock. Conflicts stutter.
Prepare(w) ==
    /\ phase[w] = "idle" /\ (phase = Idle \/ Bug = "lock")
    /\ base[w] = visible \/ Bug = "stale"
    /\ phase' = [phase EXCEPT ![w] = "temp"]
    /\ UNCHANGED <<base, visible, disk, allowed>>

SyncFile(w) ==
    /\ phase[w] = "temp" /\ Bug # "file"
    /\ phase' = [phase EXCEPT ![w] = "ready"]
    /\ UNCHANGED <<base, visible, disk, allowed>>

\* Atomic rename can reach storage before directory sync. A newly created
\* destination also has persist_noclobber's independent absence check.
Publish(w) ==
    /\ phase[w] = "ready" \/ (Bug = "file" /\ phase[w] = "temp")
    /\ base[w] = "absent" => visible = "absent"
    /\ visible' = w /\ allowed' = allowed \cup {w}
    /\ disk' \in (IF phase[w] = "ready" THEN {disk, w} ELSE {disk, w, "torn"})
    /\ phase' = [phase EXCEPT ![w] = IF @ = "ready" THEN "published" ELSE "unflushed data"]
    /\ base' = IF Bug = "retry" THEN base ELSE [base EXCEPT ![w] = w]

SyncDirectory(w) ==
    /\ phase[w] \in Published /\ Bug # "directory"
    /\ disk' \in (IF phase[w] = "unflushed data" THEN {visible, "torn"} ELSE {visible})
    /\ phase' = [phase EXCEPT ![w] = "synced"]
    /\ UNCHANGED <<base, visible, allowed>>

Acknowledge(w) ==
    /\ phase[w] = "synced" \/ (Bug = "directory" /\ phase[w] \in Published)
    /\ allowed' = {w}
    /\ phase' = [phase EXCEPT ![w] = "idle"]
    /\ base' = [base EXCEPT ![w] = w]
    /\ UNCHANGED <<visible, disk>>

\* An error releases the lock without acknowledging the save.
Fail(w) ==
    /\ phase[w] \in {"temp", "ready"} \cup Published
    /\ phase' = [phase EXCEPT ![w] = "idle"]
    /\ UNCHANGED <<base, visible, disk, allowed>>

Crash ==
    /\ visible' = disk /\ phase' = Idle
    /\ base' = [w \in Writers |-> disk]
    /\ UNCHANGED <<disk, allowed>>

Next ==
    \/ Crash
    \/ \E w \in Writers : Reload(w) \/ Prepare(w) \/ SyncFile(w) \/ Publish(w)
                        \/ SyncDirectory(w) \/ Acknowledge(w) \/ Fail(w)

TypeOK ==
    /\ phase \in [Writers -> {"idle", "temp", "ready", "published", "synced"}]
    /\ base \in [Writers -> Images] /\ disk \in Images /\ allowed \subseteq Images
Exclusive == \A w \in Writers : phase[w] # "idle" =>
    \A other \in Writers \ {w} : phase[other] = "idle"
Complete == visible \in Images
Durable == visible \in allowed
Fresh == [][\A w \in Writers :
    (phase[w] \notin Published /\ phase'[w] \in Published) => base[w] = visible]_vars
RetryBase == [][\A w \in Writers :
    (phase[w] \in Published /\ Fail(w)) => base'[w] = visible]_vars
=========================================================================
