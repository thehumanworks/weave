----------------------------- MODULE Lifecycle -----------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Bug
ASSUME Bug \in {"none", "overlap", "reopen", "cancel", "progress", "reply",
               "timeout", "late", "orphan", "hang", "override"}

\* Two different call IDs. The slot remains busy through receipt of Done.
\* cause belongs to the server. stop is the signal observed by the worker.
VARIABLES n, server, phase, cause, stop, update, wire, probes
vars == <<n, server, phase, cause, stop, update, wire, probes>>
slot == <<phase, cause, stop, update>>
Active == phase # "idle"
Open == server = "open"
Live == Open /\ cause = "live"
Tag(kind) == kind \o ToString(n)
Init ==
    /\ n = 0 /\ server = "open" /\ probes = {}
    /\ phase = "idle" /\ cause = "live" /\ stop = FALSE
    /\ update = "none" /\ wire = "-"

Admit ==
    /\ n < 2 /\ (Open \/ (Bug = "reopen" /\ server = "closing"))
    /\ ~Active \/ (Bug = "overlap" /\ stop)
    /\ n' = n + 1 /\ phase' = "ready"
    /\ cause' = "live" /\ stop' = FALSE /\ update' = "none"
    /\ UNCHANGED <<server, wire, probes>>

\* One additional request while busy and one late cancellation for ID 1.
Busy ==
    /\ Active /\ Open /\ "busy" \notin probes /\ wire = "-"
    /\ probes' = probes \cup {"busy"} /\ wire' = "busy"
    /\ UNCHANGED <<n, server, slot>>
Late ==
    /\ Active /\ Open /\ n = 2 /\ "late" \notin probes
    /\ probes' = probes \cup {"late"}
    /\ IF Bug = "late" THEN cause' = "cancel" /\ stop' = TRUE
       ELSE UNCHANGED <<cause, stop>>
    /\ UNCHANGED <<n, server, phase, update, wire>>

\* Explicit cancellation wins even after a timeout, until the reply is queued.
Interrupt(why) ==
    /\ Active /\ Open /\ (cause # "cancel" \/ Bug = "override") /\ cause # why
    /\ cause' = why /\ stop' = ~(Bug = "cancel" /\ why = "cancel")
    /\ UNCHANGED <<n, server, phase, update, wire, probes>>
Close ==
    /\ Open /\ server' = "closing" /\ stop' = Active
    /\ UNCHANGED <<n, phase, cause, update, wire, probes>>

Dispatch ==
    /\ phase = "ready" /\ ~stop /\ phase' = "running"
    /\ UNCHANGED <<n, server, cause, stop, update, wire, probes>>
Observe ==
    /\ phase = "running" /\ update = "none" /\ update' = "pending"
    /\ UNCHANGED <<n, server, phase, cause, stop, wire, probes>>
Complete ==
    /\ phase \in {"ready", "running"} /\ (Bug # "hang" \/ Open)
    /\ phase' = "done"
    /\ UNCHANGED <<n, server, cause, stop, update, wire, probes>>

\* One worker update can be pending when a stop is accepted. Only enqueuing
\* a message is under the server's control. Receipt can be arbitrarily late.
Progress ==
    /\ update = "pending" /\ update' = "seen"
    /\ IF Live \/ Bug = "progress"
       THEN wire = "-" /\ wire' = Tag("progress")
       ELSE UNCHANGED wire
    /\ UNCHANGED <<n, server, phase, cause, stop, probes>>
Drain ==
    /\ phase = "done" /\ update # "pending"
    /\ IF Open /\ (cause # "cancel" \/ Bug = "reply")
       THEN /\ wire = "-"
            /\ wire' = IF cause = "timeout" /\ Bug # "timeout"
                       THEN Tag("timeout") ELSE Tag("reply")
       ELSE UNCHANGED wire
    /\ phase' = "idle" /\ cause' = "live" /\ stop' = FALSE /\ update' = "none"
    /\ UNCHANGED <<n, server, probes>>
Transfer ==
    /\ wire # "-" /\ wire' = "-"
    /\ UNCHANGED <<n, server, slot, probes>>
BrokenPipe ==
    /\ wire # "-" /\ wire' = "-"
    /\ server' = "closing" /\ stop' = Active
    /\ UNCHANGED <<n, phase, cause, update, probes>>
Exit ==
    /\ server = "closing" /\ (~Active \/ Bug = "orphan") /\ wire = "-"
    /\ server' = "exited" /\ UNCHANGED <<n, slot, wire, probes>>

Key == ToString(n) \o "/" \o server \o "/" \o phase \o "/" \o cause
       \o (IF stop THEN "+" ELSE "-") \o "/" \o update \o "/" \o wire
       \o (IF "busy" \in probes THEN "/B" ELSE "/-")
       \o (IF "late" \in probes THEN "L" ELSE "-")
Emit(event) == IF Bug = "none" THEN PrintT(<<Key, event, Key'>>) ELSE TRUE
Work ==
    \/ Dispatch /\ Emit("dispatch")
    \/ Complete /\ Emit("complete")
    \/ Progress /\ Emit("progress")
    \/ Drain /\ Emit("drain")
    \/ Transfer /\ Emit("transfer")
    \/ BrokenPipe /\ Emit("lost")
    \/ Exit /\ Emit("exit")
Quiet == ~Active /\ wire = "-" /\ server # "closing"
Next ==
    \/ Work
    \/ Admit /\ Emit("admit")
    \/ Busy /\ Emit("busy")
    \/ Late /\ Emit("late")
    \/ Observe /\ Emit("observe")
    \/ Interrupt("cancel") /\ Emit("cancel")
    \/ Interrupt("timeout") /\ Emit("timeout")
    \/ Close /\ Emit("close")
    \/ (Quiet \/ (Bug = "hang" /\ ~Open)) /\ UNCHANGED vars
Spec == Init /\ [][Next]_vars /\ WF_vars(Work)
Settles == <>[]Quiet

Serial == [][n' # n => Open /\ ~Active]_vars
Targeted == [][("late" \in probes' \ probes) => UNCHANGED slot]_vars
Sticky == [][cause = "cancel" /\ Active' => cause' = "cancel"]_vars
Signals == stop = (Active /\ ~Live)
NoStart == [][(phase = "ready" /\ phase' = "running") => Live]_vars
Reports == [][(wire = "-" /\ wire' = Tag("progress")) =>
              (Live /\ update = "pending")]_vars
Result ==
    /\ Active /\ ~Active' =>
        /\ phase = "done" /\ update # "pending"
        /\ CASE Live -> wire = "-" /\ wire' = Tag("reply")
             [] Open /\ cause = "timeout" -> wire = "-" /\ wire' = Tag("timeout")
             [] OTHER -> UNCHANGED wire
    /\ wire = "-" /\ wire' \in {Tag("reply"), Tag("timeout")} => Active /\ ~Active'
Terminals == [][Result]_vars
Drained == server = "exited" => ~Active /\ wire = "-"
\* Deliberately overstrong. A transfer can complete after cancellation.
NoLateArrival == [][Open /\ Open' /\ cause = "cancel" /\ wire = Tag("progress")
                     => wire' # "-"]_vars
=============================================================================
