--------------------------- MODULE Coauthor --------------------------------
EXTENDS Sequences, TLC

CONSTANT Bug
ASSUME Bug \in {"none", "writer", "premature", "unchecked", "lost", "conflict", "activate", "binding",
                "spacing", "generation", "rearm", "snapshot", "launch"}

\* Two independent permissions pre-exist. The operator approved publishing
\* a replacement. The listener is armed only for the base workflow.
VARIABLES edit, delivery, source, formatted, restored, snapshot, worker
vars == <<edit, delivery, source, formatted, restored, snapshot, worker>>
run == <<delivery, snapshot, worker>>
Init ==
    /\ edit = "approved" /\ delivery = "open" /\ source = "base"
    /\ formatted = FALSE /\ restored = FALSE /\ snapshot = "none" /\ worker = "none"

\* One other writer may reformat the original file. One undo can restore
\* the exact base after either publication, before or after observation.
Format ==
    /\ ~formatted /\ source = "base" /\ source' = "space" /\ formatted' = TRUE
    /\ UNCHANGED <<edit, run, restored>>
Undo ==
    /\ ~restored /\ source # "base" /\ source' = "base" /\ restored' = TRUE
    /\ delivery' = IF Bug = "rearm" /\ delivery = "stopped" THEN "open" ELSE delivery
    /\ UNCHANGED <<edit, formatted, snapshot, worker>>

\* Rechecking alone does not spend a grant. Commit to the attempt before
\* taking the document lock, so even a failed compare consumes permission.
Recheck ==
    /\ edit = "approved"
    /\ edit' = IF source = "base" THEN "reviewed" ELSE "stale"
    /\ UNCHANGED <<run, source, formatted, restored>>
Retry ==
    /\ edit = "stale"
    /\ edit' = IF source = "base" /\ Bug # "premature" THEN "reviewed" ELSE "abandon"
    /\ UNCHANGED <<run, source, formatted, restored>>
Spend ==
    /\ edit = "reviewed" /\ edit' = "spent"
    /\ UNCHANGED <<run, source, formatted, restored>>
Publish ==
    /\ (edit = "spent" \/ (edit = "reviewed" /\ Bug = "unchecked"))
    /\ LET ok == source = "base" \/ Bug = "writer" IN
       /\ edit' = IF ok THEN "published" ELSE "conflict"
       /\ source' = IF ok THEN "patch" ELSE source
       /\ delivery' = IF ok /\ Bug = "activate" THEN "started" ELSE delivery
    /\ UNCHANGED <<formatted, restored, snapshot, worker>>
Finish(result) ==
    /\ edit = "published" /\ edit' = result
    /\ UNCHANGED <<run, source, formatted, restored>>
Duplicate ==
    /\ edit \in {"lost", "conflict"} /\ edit' = "closed"
    /\ source' = IF Bug = edit /\ source = "base" THEN "patch" ELSE source
    /\ UNCHANGED <<run, formatted, restored>>

\* The final source observation occurs after obtaining the SQLite writer.
\* It is separate from SQL commit, the document lock and worker dispatch.
Offer ==
    /\ delivery = "open"
    /\ delivery' = IF source = "base" THEN "waiting" ELSE "stopped"
    /\ UNCHANGED <<edit, source, formatted, restored, snapshot, worker>>
Observe ==
    /\ delivery = "waiting"
    /\ LET ok == (source = "base" /\ ~(restored /\ Bug = "generation"))
                 \/ (source = "patch" /\ Bug = "binding")
                 \/ (source = "space" /\ Bug = "spacing")
       IN delivery' = IF ok THEN "checked" ELSE "stopped"
    /\ UNCHANGED <<edit, source, formatted, restored, snapshot, worker>>
Commit ==
    /\ delivery = "checked" /\ delivery' = "pending"
    /\ snapshot' = IF Bug = "snapshot" THEN source ELSE "base"
    /\ UNCHANGED <<edit, source, formatted, restored, worker>>
Launch ==
    /\ delivery = "pending" /\ delivery' = "started"
    /\ worker' = IF Bug = "launch" THEN source ELSE snapshot
    /\ UNCHANGED <<edit, source, formatted, restored, snapshot>>

Key == edit \o "/" \o delivery \o "/" \o source \o "/" \o snapshot \o "/" \o worker
       \o (IF formatted THEN "+" ELSE "-") \o (IF restored THEN "+" ELSE "-")
Emit(action) == IF Bug = "none" THEN PrintT(<<Key, action, Key'>>) ELSE TRUE
Quiet == edit \in {"abandon", "closed", "reply"} /\ delivery \in {"started", "stopped"}
Progress ==
    \/ Recheck /\ Emit("recheck")
    \/ Retry /\ Emit("retry")
    \/ Spend /\ Emit("spend")
    \/ Publish /\ Emit("publish")
    \/ Finish("reply") /\ Emit("reply")
    \/ Finish("lost") /\ Emit("lost")
    \/ Duplicate /\ Emit("duplicate")
    \/ Offer /\ Emit("offer")
    \/ Observe /\ Emit("observe")
    \/ Commit /\ Emit("commit")
    \/ Launch /\ Emit("launch")
Next ==
    \/ Progress
    \/ Format /\ Emit("format")
    \/ Undo /\ Emit("undo")
    \/ Quiet /\ UNCHANGED vars
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[]Quiet

Compare == [][edit = "spent" /\ edit' = "published" => source = "base"]_vars
Retryable == [][edit = "stale" /\ edit' # edit /\ source = "base" => edit' = "reviewed"]_vars
Claimed == [][edit # "published" /\ edit' = "published" => edit = "spent"]_vars
Once == [][edit # "closed" /\ edit' = "closed" => source' = source]_vars
Inert == [][edit' # edit => UNCHANGED run]_vars
Current == [][delivery = "waiting" /\ delivery' = "checked" => source = "base"]_vars
Exact == [][delivery = "waiting" /\ delivery' # delivery /\ source = "base"
            => delivery' = "checked"]_vars
Sticky == [][delivery = "stopped" => delivery' = "stopped"]_vars
Frozen == snapshot \in {"none", "base"}
Approved == worker \in {"none", "base"}

\* Intentionally false on a correct implementation. The edit can overtake
\* the selected snapshot between its last read and the SQLite commit.
NoOvertake == [][delivery = "checked" /\ delivery' = "pending" => source # "patch"]_vars
=============================================================================
