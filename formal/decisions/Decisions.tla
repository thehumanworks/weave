---------------------------- MODULE Decisions ------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Fault
ASSUME Fault \in {"none","dropGrant","dropCopy","normal","split","leak",
    "limit","save","discard","failed","once","resize","locked","lostTap","wedged"}

VARIABLES page, held, used, matched, last, violation
state == <<page,held,used,matched>>
vars == <<state,last,violation>>

Limit == 4 * 1024 * 1024
End == <<"ESC","[","2","0","1","~">>
N == Len(End)
Buttons == {"Grant","Copy"}
Keys == {"s","d"}
Init ==
    /\ page \in Buttons \cup {"choose"}
    /\ held = "-" /\ last = "-"
    /\ used = 0 /\ matched = 0 /\ violation = "-"

\* Start after ESC[200~ and an inert prefix. Branch on every subsequent
\* byte and on a read boundary at every partial match. The buffer stops
\* growing one byte beyond the largest accepted paste + terminator.
Reading == used # 0
Events ==
    CASE Reading -> {"ESC","[","2","0","1","~","y","gap"}
    [] page \in Buttons -> {"down","up","key","begin"}
    [] page = "choose" -> {"down","up","key","begin","s","d","failS","failD"}
    [] OTHER -> {"down","up","key","begin","s","d","resize"}

Prefix(c) ==
    CASE c = "gap" -> IF Fault = "split" THEN 0 ELSE matched
    [] Fault = "wedged" /\ c = "~" -> 0
    [] c = End[matched+1] -> matched + 1
    [] c = "ESC" -> 1
    [] OTHER -> 0
Size(c) == IF c = "gap" \/ used > Limit + N THEN used ELSE used + 1
Decode(c) ==
    CASE ~Reading -> c
    [] Fault = "leak" /\ used > Limit + N /\ c = "y" -> "y"
    [] Prefix(c) # N -> "-"
    [] Size(c) - N < Limit \/ (Size(c) - N = Limit /\ Fault # "limit") -> "paste"
    [] (Fault = "dropGrant" /\ page = "Grant") \/ (Fault = "dropCopy" /\ page = "Copy") -> "-"
    [] OTHER -> "oversize"
Key(c) == CASE c = "failS" -> "s" [] c = "failD" -> "d" [] OTHER -> c

Dispatch(c,k) ==
    CASE k \in Keys /\ k = held -> "blocked"
    [] page = "choose" /\ k \in Keys ->
        CASE c \in {"failS","failD"} -> "failed"
        [] k = "s" -> "saveThen"
        [] OTHER -> "discardThen"
    [] k \in Keys -> IF k = "s" THEN "save" ELSE "delete"
    [] k = "up" /\ held = "down" /\ Fault # "lostTap" -> page
    [] OTHER -> k

Remember(k,op) ==
    CASE op = "blocked" -> IF Fault = "once" /\ page = "board" /\ held = "s" THEN "-" ELSE held
    [] op = "saveThen" /\ Fault = "save" -> "-"
    [] op = "discardThen" /\ Fault = "discard" -> "-"
    [] op = "failed" /\ Fault = "failed" -> "-"
    [] k \in Keys /\ page = "choose" -> k
    [] k = "down" /\ page \in Buttons -> "down"
    [] k = "resize" /\ Fault = "resize" /\ held = "s" -> "-"
    [] Fault = "normal" /\ page = "Copy" /\ k = "paste" -> held
    [] Fault = "locked" /\ page = "board" /\ k = "key" -> held
    [] k \in {"-","begin","resize"} -> held
    [] k = "up" /\ held # "down" -> held
    [] OTHER -> "-"

\* last records the operator's gesture independently of what reaches
\* the editor. Even a silently dropped paste ends that gesture.
Intent(c) ==
    CASE Reading -> IF Prefix(c) = N THEN "-" ELSE last
    [] c \in {"up","resize"} /\ last \in Keys -> last
    [] c = "begin" -> last
    [] c = "down" /\ page \in Buttons -> "down"
    [] Key(c) \in Keys /\ (page = "choose" \/ Key(c) = last) -> Key(c)
    [] OTHER -> "-"

Audit(c,k,op) ==
    CASE c = "gap" /\ matched' # matched -> "split"
    [] Reading /\ Prefix(c) # N /\ op # "-" -> "payload/" \o op
    [] k = "oversize" /\ used + 1 = Limit + N -> "rejected-limit"
    [] c = "up" /\ last # "down" /\ op \in Buttons -> "stale/" \o op
    [] c = "up" /\ last = "down" /\ op # page -> "lost-tap"
    [] k \in Keys /\ k = last /\ op # "blocked" ->
        IF page = "choose" THEN "repeat/choose" ELSE "repeat/board/" \o op
    [] k \in Keys /\ k # last /\ op = "blocked" -> "locked"
    [] OTHER -> "-"

Step(c,logEdge) ==
    LET k == Key(Decode(c))
        op == Dispatch(c,k)
    IN /\ page' = CASE op \in {"saveThen","discardThen"} -> "board"
                  [] op \in Buttons \cup {"save","delete"} -> "done"
                  [] OTHER -> page
       /\ held' = Remember(k,op)
       /\ used' = CASE c = "begin" -> Limit - N
                  [] Reading /\ Prefix(c) # N -> Size(c)
                  [] OTHER -> 0
       /\ matched' = IF used' # 0 /\ Reading THEN Prefix(c) ELSE 0
       /\ last' = Intent(c)
       /\ violation' = Audit(c,k,op)
       /\ IF logEdge THEN PrintT(<<state,c,op,state'>>) ELSE TRUE

Next ==
    \/ page # "done" /\ \E c \in Events : Step(c,Fault = "none")
    \/ page = "done" /\ UNCHANGED vars
Safe == violation = "-"

\* If an operator eventually just completes the marker and retries a
\* deliberate gesture, that gesture can finish. There is no deadline.
Retry ==
    /\ page # "done"
    /\ LET allowed == CASE Reading -> {End[matched+1]}
                       [] page \in Buttons -> {IF last = "down" THEN "up" ELSE "down"}
                       [] last \in Keys -> {"key","down"}
                       [] OTHER -> Keys
       IN \E c \in allowed : Step(c,FALSE)
Spec == Init /\ [][Next]_vars
Progress == (<>[][Retry]_vars /\ WF_vars(Retry)) => <>(page = "done")
=============================================================================
