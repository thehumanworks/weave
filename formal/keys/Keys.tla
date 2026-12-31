------------------------------- MODULE Keys ----------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Fault
ASSUME Fault \in {"none", "toggle", "again", "bounce", "resize", "geometry",
    "early", "missed", "escape", "late", "quit", "hidden", "cursor", "text",
    "apply", "deferred", "publish", "ignored", "suppress", "locked"}

VARIABLES page, usable, job, unread, launches, armed, dirty, buffer, cursor, refused, violation
state == <<page,usable,job,unread,launches,armed,dirty,buffer,cursor,refused>>
vars == <<state,violation>>
Active == job \in {"running","stopping"}
Board == page = "canvas"
Editing == page = "edit"
Pending == launches < 2 /\ page # "quit"
Init ==
    /\ page = "canvas" /\ usable = TRUE /\ job = "idle" /\ unread = FALSE
    /\ launches = 0 /\ armed = TRUE /\ dirty \in BOOLEAN
    /\ buffer = <<>> /\ cursor = 0 /\ refused = FALSE /\ violation = "-"

\* User keys may repeat throughout a worker's lifetime. The join is
\* distinct from the last task update and can arrive during any mode.
KeysIn == {"r","ctrl","q","back","hide","show"}
    \cup (IF usable /\ Board THEN {"inspect","edit","move","save"} ELSE {})
    \cup (IF usable /\ Editing THEN {"apply"} ELSE {})

Run ==
    CASE Fault = "toggle" /\ Active -> "stop"
    [] Fault = "suppress" /\ Active -> "-"
    [] Active \/ (unread /\ Fault # "again") -> "inspect"
    [] Fault = "locked" /\ job = "finished" -> "-"
    [] OTHER -> "launch"
Interrupt ==
    CASE Fault = "ignored" /\ ~usable /\ Active -> "-"
    [] Fault = "publish" /\ dirty /\ Active -> "save"
    [] Active -> "stop"
    [] Fault = "late" /\ job = "cancelled" /\ Editing -> "back"
    [] Fault = "quit" /\ job = "cancelled" /\ Board /\ ~dirty -> "quit"
    [] OTHER -> "-"
Dispatch(k) ==
    CASE k = "join" -> IF Fault = "deferred" /\ refused THEN "commit" ELSE "join"
    [] k = "ctrl" -> Interrupt
    [] k \in {"hide","show"} -> "resize"
    [] k = "q" /\ ~Active /\ ~dirty /\ (Board \/ (~usable /\ Editing /\ Fault = "hidden")) -> "quit"
    [] ~usable -> "-"
    [] k = "back" -> IF Board THEN "-" ELSE "back"
    [] page = "ask" -> "-"
    [] Editing /\ k = "apply" -> IF Active /\ Fault # "apply" THEN "reject" ELSE "commit"
    [] Editing -> "type"
    [] page = "inspect" -> IF k = "q" \/ Fault = "bounce" THEN "back" ELSE "-"
    [] k = "q" -> "ask"
    [] k = "r" -> Run
    [] OTHER -> k

\* This guard tracks the operator's separate action independently of
\* the UI's unread flag. Merely returning to the board never suffices.
Rearm(k) ==
    usable /\ ((page = "inspect" /\ ~Active /\ k \in {"back","q"})
               \/ (Editing /\ k = "apply" /\ ~Active))

\* Record one insertion between two tokens. Further letters
\* share the 'type' label and preserve the changed-buffer class.
Step(k,op) ==
    /\ usable' = IF op = "resize" THEN k = "show" ELSE usable
    /\ launches' = IF op = "launch" THEN launches + 1 ELSE launches
    /\ armed' = (op # "launch" /\ (armed \/ Rearm(k)))
    /\ job' = CASE op = "launch" -> "running"
               [] op = "stop" -> "stopping"
               [] op = "join" -> IF job = "stopping" THEN "cancelled" ELSE "finished"
               [] op = "commit" -> "idle"
               [] OTHER -> job
    /\ unread' = CASE op \in {"inspect","launch","commit"} -> FALSE
                  [] op = "join" -> (page # "inspect" \/ Fault = "missed") /\ Fault # "early"
                  [] op = "resize" /\ Fault = "resize" -> FALSE
                  [] op = "move" /\ Fault = "geometry" -> FALSE
                  [] OTHER -> unread
    /\ dirty' = CASE op = "save" -> FALSE [] op \in {"move","commit"} -> TRUE [] OTHER -> dirty
    /\ page' = CASE op \in {"inspect","edit","quit","ask"} -> op
                [] op \in {"commit","back"} \/ (Editing /\ op = "stop" /\ Fault = "escape") -> "canvas"
                [] OTHER -> page
    /\ refused' = (page' = "edit" /\ (refused \/ op = "reject"))
    /\ LET insert == op = "type" /\ Len(buffer) = 2
       IN /\ buffer' = CASE page' # "edit" -> <<>>
                       [] op = "edit" -> <<"L","R">>
                       [] insert -> <<"L",k,"R">>
                       [] Fault = "text" /\ op = "join" /\ job = "stopping" -> <<"L">>
                       [] OTHER -> buffer
          /\ cursor' = CASE page' # "edit" -> 0
                       [] op = "edit" -> 1
                       [] insert -> cursor + 1
                       [] Fault = "cursor" /\ k = "hide" -> Len(buffer)
                       [] OTHER -> cursor

\* Observe dispatch and its actual effects. Record only violations so
\* that benign repetitions and resizes can cycle without a history cap.
Audit(k,op) ==
    CASE op = "launch" /\ ~(armed /\ Board /\ usable /\ ~Active /\ k = "r") -> "repeat"
    [] op = "stop" /\ k # "ctrl" -> "toggle"
    [] op = "quit" /\ ~(Board /\ ~dirty /\ ~Active /\ k = "q") -> "quit"
    [] op = "commit" /\ ~(Editing /\ usable /\ ~Active /\ k = "apply") -> "commit"
    [] op = "save" /\ ~(Board /\ usable /\ k = "save") -> "save"
    [] Editing /\ ~(usable /\ (k \in {"r","q","back"} \/ (k = "apply" /\ ~Active)))
       /\ <<page,buffer,cursor,dirty>> # <<page',buffer',cursor',dirty'>> -> "field"
    [] op = "join" /\ unread' # (page # "inspect") -> "view"
    [] k = "r" /\ usable /\ Board /\ (Active \/ unread) /\ page' # "inspect" -> "view"
    [] k = "r" /\ usable /\ Board /\ armed /\ op # "launch" -> "locked"
    [] Active /\ k = "ctrl" /\ job' # "stopping" -> "miss"
    [] OTHER -> "-"

Input(k) ==
    /\ Pending
    /\ LET op == Dispatch(k)
       IN /\ Step(k,op)
          /\ LET fault == Audit(k,op)
             IN violation' = IF fault = "-" THEN "-" ELSE fault \o "/" \o k \o "/" \o op
          /\ IF Fault = "none" THEN PrintT(<<state,k,op,state'>>) ELSE TRUE
Complete == Active /\ Input("join")
Next ==
    \/ \E k \in KeysIn : Input(k)
    \/ Complete
    \/ ~Pending /\ UNCHANGED vars
Spec == Init /\ [][Next]_vars /\ WF_vars(Complete)
Safe == violation = "-"
Closed == (Active /\ launches = 1) ~> ~Active
\* Deliberately false even with all protection in place.
NeverAfterReview == [][launches = 1 /\ job = "finished" => launches' # 2]_vars
===============================================================================
