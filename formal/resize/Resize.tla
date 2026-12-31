----------------------------- MODULE Resize ----------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Fault
ASSUME Fault \in {"none","delete","fresh","draft","grow","desktop","held","paste","second",
                  "key","save","discard","enter","focus","header","footer","refresh","trust"}

Reviews == {"delete","fresh"}
Drafts == {"draft","grow","desktop"}
Prompts == Reviews \cup Drafts \cup {"stop","remove"}
Guards == Reviews \cup {"save"}
Effects == Guards \cup {"discard","stop","remove"}
Keys == {"a","y","s","d","enter","end","esc","paste"}
Empty == <<<<0,0>>,"-">>

\* One change, then a return to the original dimensions. Each is a new
\* viewport even when the same logical action reappears at the same cell.
Width(k,n) ==
    CASE k \in Reviews -> 22
    [] k = "grow" -> IF n = 1 THEN 38 ELSE 22
    [] k = "desktop" -> IF n = 1 THEN 38 ELSE 124
    [] OTHER -> IF n = 1 THEN 22 ELSE 38
Height(k,n) ==
    IF n = 1 /\ k \in Reviews THEN (IF k = "delete" THEN 14 ELSE 10)
    ELSE IF k = "desktop" THEN 35 ELSE 20
Old(k) ==
    CASE k = "delete" -> <<7,12>> [] k = "fresh" -> <<9,8>>
    [] k = "desktop" -> <<30,1>> [] OTHER -> <<12,0>>
Last(k) == IF k \in Drafts THEN "discard" ELSE k
Shortcut(k) == IF k \in Reviews \cup {"remove"} THEN "y" ELSE "d"

VARIABLES kind, epoch, paused, ready, focus, changed, copied, grip, invalid, via, outcome
vars == <<kind,epoch,paused,ready,focus,changed,copied,grip,invalid,via,outcome>>
w == Width(kind,epoch)
h == Height(kind,epoch)
pending == outcome = "-"

\* Each slot names a physical point. Keep the point in the captured
\* button so a later release tests the original coordinate.
ResumePoint ==
    CASE Fault = "header" /\ kind \notin Reviews -> <<w-2,0>>
    [] Fault = "footer" /\ kind \in Reviews -> <<w \div 4,h-1>>
    [] OTHER -> <<w \div 2,2>>
Slots == {"old","back","primary","right","left"}
         \cup (IF paused \/ via = "review" THEN {"review"} ELSE {})
Point(slot) ==
    CASE slot = "old" -> Old(kind) [] slot = "back" -> <<0,h-1>>
    [] slot = "primary" -> <<w \div 4,h-1>>
    [] slot = "left" -> <<0,1>> [] slot = "right" -> <<w-1,0>>
    [] slot = "review" -> ResumePoint
Hit(p) ==
    LET x == p[1]  y == p[2]
        span == IF w > 26 THEN 24 ELSE w-2
        left == (w-span) \div 2
        resume == IF ResumePoint[2] \in {2,3}
                  THEN y \in {2,3} /\ x \in left..(left+span-1) ELSE p = ResumePoint
    IN CASE x >= w \/ y >= h -> "-"
       [] paused -> IF resume THEN "review"
                    ELSE IF y >= h-2 /\ x < w \div 4 THEN "back" ELSE "-"
       [] y >= h-2 -> IF x < w \div 4 THEN "back"
                       ELSE IF kind \in Reviews /\ x < w \div 2 THEN kind ELSE "-"
       [] y < 2 /\ kind \notin Reviews -> IF x >= w \div 2 THEN Last(kind)
                                          ELSE IF kind \in Drafts THEN "save" ELSE "back"
       [] OTHER -> "-"

\* Begin just after opening the exact decision, before any resize.
Init ==
    /\ kind \in Prompts /\ epoch = 0 /\ paused = FALSE /\ ready = TRUE /\ focus = "back"
    /\ changed = FALSE /\ copied = FALSE /\ grip = Empty /\ invalid = FALSE /\ via = "-" /\ pending

Resize ==
    /\ pending /\ epoch < 2 /\ epoch' = epoch+1 /\ ready' = FALSE
    /\ paused' = ~(Fault = kind \/ (Fault = "second" /\ epoch = 1))
    /\ focus' = IF Fault = "focus" /\ focus # "back" THEN "old" ELSE "back"
    /\ grip' = IF Fault = "held" /\ grip[2] = "review" THEN grip ELSE Empty
    /\ invalid' = (grip' # Empty) /\ via' = "-"
    /\ UNCHANGED <<kind,changed,copied,outcome>>

Change ==
    /\ pending /\ ~changed /\ kind \in Reviews \cup Drafts /\ changed' = TRUE
    /\ UNCHANGED <<kind,epoch,paused,ready,focus,copied,grip,invalid,via,outcome>>

Press(slot) ==
    /\ pending /\ slot \in Slots
    /\ LET p == Point(slot)  a == Hit(p)
       IN grip' = IF a = "-" THEN Empty ELSE <<p,a>>
    /\ invalid' = FALSE
    /\ UNCHANGED <<kind,epoch,paused,ready,focus,changed,copied,via,outcome>>

\* Stop observing at the first effect, local refusal or cancellation.
Dispatch(a,source) ==
    LET rearm == a = "review"
        check == a \in Guards /\ changed /\ ~copied /\ (Fault # "trust" \/ epoch = 0)
    IN /\ paused' = (paused /\ ~rearm)
       /\ ready' = (ready \/ rearm)
       /\ focus' = IF a = "select" THEN "last" ELSE focus
       /\ copied' = (copied \/ (rearm /\ changed /\ Fault = "refresh"))
       /\ outcome' = IF a \in Effects \cup {"back"} THEN (IF check THEN "refused" ELSE a) ELSE "-"
       /\ via' = CASE source = "up" /\ invalid /\ a # "-" -> "cancelled"
                 [] source = "up" /\ rearm -> "review"
                 [] source = "up" /\ a \in Effects /\ via = "review" /\ grip[1] = ResumePoint -> "repeat"
                 [] source = "up" /\ a \in Effects /\ grip[1] = Old(kind) -> "old"
                 [] outcome' # "-" -> source
                 [] OTHER -> "-"
       /\ grip' = IF source = "paste" /\ Fault = "paste" /\ epoch > 0 /\ grip[2] \in Effects THEN grip ELSE Empty
       /\ invalid' = (grip' # Empty)
       /\ UNCHANGED <<kind,epoch,changed>>

Release ==
    /\ pending
    /\ Dispatch(IF grip = Empty THEN "-" ELSE IF Hit(grip[1]) = grip[2] THEN grip[2] ELSE "-", "up")

KeyAction(k) ==
    CASE k = "esc" -> "back"
    [] paused /\ k = "a" -> "review"
    [] paused /\ k = "y" /\ Fault = "key" /\ kind \in Reviews -> kind
    [] paused /\ k = "s" /\ Fault = "save" /\ kind \in Drafts -> "save"
    [] paused /\ k = "d" /\ Fault = "discard" /\ kind \in Drafts -> "discard"
    [] paused /\ k = "enter" /\ Fault = "enter" /\ kind \in Drafts -> Last(kind)
    [] paused -> "-"
    [] k = Shortcut(kind) -> Last(kind)
    [] k = "s" /\ kind \in Drafts -> "save"
    [] k = "end" /\ kind \notin Reviews -> "select"
    [] k = "enter" -> IF focus = "back" THEN "back" ELSE Last(kind)
    [] OTHER -> "-"
Key(k) == pending /\ Dispatch(KeyAction(k),k)

Label == <<kind,epoch,paused,ready,focus,changed,copied,grip,invalid,via,outcome>>
Log(step) == IF Fault = "none" THEN PrintT(<<Label,step,Label'>>) ELSE TRUE
Next ==
    \/ Resize /\ Log("resize")
    \/ Change /\ Log("change")
    \/ \E s \in Slots : Press(s) /\ Log("down/" \o s)
    \/ Release /\ Log("up")
    \/ \E k \in Keys : Key(k) /\ Log(k)
    \/ ~pending /\ UNCHANGED vars
Proceed == Key(IF paused THEN "a" ELSE Shortcut(kind))
Spec == Init /\ [][Next]_vars /\ WF_vars(Proceed)
Settles == <>[](~pending)

Reviewed == outcome \in Effects => ready
Quiet == outcome \in Effects => ~paused
Held == via # "cancelled"
Separate == via # "repeat"
Focus == via = "enter" /\ outcome \in Effects => focus # "old"
Fresh == outcome \in Guards => ~changed
Preserved == ~copied

\* Export each distinct layout once. Unlike pointer histories, this
\* includes both button rows, edges and inactive cells.
ReportGrid ==
    IF pending /\ ~changed /\ via = "-" /\ grip = Empty /\ focus = "back"
       /\ (epoch < 2 \/ paused)
    THEN PrintT(<<"layout",kind,w,h,paused,
                   [row \in 1..h |-> [col \in 1..w |-> Hit(<<col-1,row-1>>)]]>>)
    ELSE TRUE

\* Negative controls require a pointer dispatch at the real crossing,
\* and a genuine keyboard path after deliberate rearming.
OldTap == via = "old" /\ epoch = 1 /\ ~ready => outcome \notin Effects
Forever == epoch > 0 /\ kind = "fresh" /\ via = "y" => outcome # "fresh"
===============================================================================
