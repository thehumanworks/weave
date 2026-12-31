----------------------------- MODULE Admission ------------------------------
EXTENDS Naturals, Sequences, TLC

Operations == {"create", "repair", "freeze", "hook"}
CONSTANT Bug
ASSUME Bug \in Operations \cup {"none", "evidence", "source", "discard"}

\* Start after exact review and durable grant consumption. The original
\* snapshot, owner, run ID and revision are fixed. Evidence 0 was reviewed.
\* For a fresh run this is the source file. For recovery it is saved state.
VARIABLES op, evidence, phase, stop, journal, report
vars == <<op, evidence, phase, stop, journal, report>>
before == {"spent", "waiting", "selected"}
terminal == {"refused", "stored"}

Init ==
    /\ op \in Operations /\ evidence = 0
    /\ phase = "spent" /\ stop = "none"
    /\ journal = "old" /\ report = "none"

\* A stopped database was replaced before the run owner lock was acquired.
\* Even equal revision numbers and workflow bytes can hide different records.
Restore ==
    /\ op # "create" /\ phase = "spent"
    /\ evidence = 0 /\ evidence' = 1
    /\ UNCHANGED <<op, phase, stop, journal, report>>

\* The source can change while an INSERT is waiting for another writer.
\* Beyond the last read the selected snapshot is immutable.
Edit ==
    /\ op = "create" /\ phase = "waiting"
    /\ evidence = 0 /\ evidence' = 1
    /\ UNCHANGED <<op, phase, stop, journal, report>>

Cancel ==
    /\ phase \notin terminal /\ stop = "none"
    /\ stop' = IF phase \in before THEN "early" ELSE "late"
    /\ UNCHANGED <<op, evidence, phase, journal, report>>

Owner ==
    /\ phase = "spent"
    /\ phase' = IF stop = "none" /\ (evidence = 0 \/ Bug = "evidence")
                THEN "waiting" ELSE "refused"
    /\ UNCHANGED <<op, evidence, stop, journal, report>>

Confirm ==
    /\ op = "create" /\ phase = "waiting"
    /\ phase' = IF stop = "none" /\ (evidence = 0 \/ Bug = "source")
                THEN "selected" ELSE "refused"
    /\ UNCHANGED <<op, evidence, stop, journal, report>>

\* The final load of the cancellation flag follows SQLite writer acquisition.
\* While waiting the owner is held but no run has been created or changed.
\* Cancellation can race the subsequent COMMIT after this admission point.
Admit ==
    /\ phase = IF op = "create" THEN "selected" ELSE "waiting"
    /\ phase' = IF stop = "none" \/ Bug = op THEN "writing" ELSE "refused"
    /\ UNCHANGED <<op, evidence, stop, journal, report>>

Fail ==
    /\ phase \in {"waiting", "selected", "writing"} /\ phase' = "refused"
    /\ UNCHANGED <<op, evidence, stop, journal, report>>

Commit ==
    /\ phase = "writing" /\ phase' = "active" /\ journal' = "initial"
    /\ UNCHANGED <<op, evidence, stop, report>>

\* One representative post-admission worker. Success may race cancellation.
Launch ==
    /\ phase = "active" /\ stop = "none" /\ phase' = "worker"
    /\ UNCHANGED <<op, evidence, stop, journal, report>>

Observe ==
    /\ phase = "worker" \/ (phase = "active" /\ stop = "late")
    /\ phase' = "observed"
    /\ report' \in (IF phase = "worker" THEN {"success"} ELSE {})
                    \cup (IF stop = "late" THEN {"cancelled"} ELSE {"failed"})
    /\ UNCHANGED <<op, evidence, stop, journal>>

Record ==
    /\ phase = "observed" /\ phase' = "stored"
    /\ journal' = IF Bug = "discard" /\ stop = "late" THEN journal ELSE report
    /\ UNCHANGED <<op, evidence, stop, report>>

Key == op \o ToString(evidence) \o "/" \o phase \o "/" \o stop
       \o "/" \o journal \o "/" \o report
Emit(event) == IF Bug = "none" THEN PrintT(<<Key, event, Key'>>) ELSE TRUE
Progress ==
    \/ Owner /\ Emit("owner")
    \/ Confirm /\ Emit("confirm")
    \/ Admit /\ Emit("admit")
    \/ Commit /\ Emit("commit")
    \/ Launch /\ Emit("launch")
    \/ Observe /\ Emit("observe")
    \/ Record /\ Emit("record")
Next ==
    \/ Progress
    \/ Restore /\ Emit("restore")
    \/ Edit /\ Emit("edit")
    \/ Cancel /\ Emit("cancel")
    \/ Fail /\ Emit("fail")
    \/ phase \in terminal /\ UNCHANGED vars

Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[] (phase \in terminal)
Unchanged == stop = "early" => journal = "old"
Reviewed == evidence = 1 => journal = "old"
Recorded == phase = "stored" => journal = report
SuccessKept == phase = "stored" /\ report = "success" => journal = "success"
\* Intentionally too strong. Admission can precede cancellation and commit.
NoLateCommit == [][journal = "old" /\ journal' = "initial" => stop = "none"]_vars
=============================================================================
