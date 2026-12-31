------------------------------- MODULE Touch ----------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Bug
ASSUME Bug \in {"none", "back", "place", "cut", "apply", "drag", "resize",
              "retarget", "finish", "allow", "withdraw", "carry", "sticky", "drop",
              "active", "completed", "shared", "late", "stuck",
              "list", "quitRows", "openRows", "path", "saveRight", "armed", "receipt"}

\* The two rows of each footer share hit testing. Column numbers are
\* zero-based. Both a short ordinary menu and a blank phone canvas can
\* expose a four-button canvas after Back.
Widths == {22, 32, 38, 124}
Height(w) == CASE w = 22 -> 9 [] w = 32 -> 12 [] w = 38 -> 20 [] w = 124 -> 35
Returning == {"back", "place", "cut", "apply"}
Questions == {"allow", "withdraw", "withdrawOnly"}
Consents == {"grant", "revoke"}
Menus == {"quit", "stopQuit", "open", "deleteKey"}
Requests == Menus \cup {"applyPath"}
Decisions == {"saveQuit", "discardQuit", "endQuit", "saveOpen", "discardOpen", "removeKey"}
Fallible == {"saveQuit", "saveOpen", "discardOpen", "removeKey", "saveKey"}
Origins == Returning \cup Questions \cup Consents \cup {"start", "stop", "scroll"}
           \cup Requests \cup Decisions \cup {"saveKey"}
Smaller(a,b) == IF a < b THEN a ELSE b
Right(w) == IF w < 32 THEN w \div 4 ELSE Smaller(w \div 4, w \div 2 - 10)
Grant(w,op) ==
    IF w < 30 THEN 5..(IF op = "grant" THEN 9 ELSE 11)
    ELSE (w \div 4)..(w \div 2 - 1)

\* Start and end of the last two targets on a ready canvas.
Boundary(w,flow,n) ==
    IF flow /\ w < 30
    THEN LET a == 2 * (w \div 8) IN a + ((4 - n) * (w - a)) \div 4
    ELSE LET k == IF flow \/ w >= 68 THEN 7 ELSE IF w < 30 THEN 4 ELSE 6
         IN ((k - n) * w) \div k

\* Both rows of a decision are live. A menu item can appear in any
\* page slot. Each half of the menu width is equivalent for requests.
Rows(op,w) ==
    CASE op \in Menus -> 2..(1 + 2 * ((Height(w) - 5) \div 2))
    [] op \in Decisions -> {0,1}
    [] op = "stop" -> {0}
    [] OTHER -> {Height(w) - 2}
Cells(op,w,flow) ==
    CASE op = "back" -> 0..(IF Bug = "back" THEN w - 1 ELSE w \div 4 - 1)
    [] op \in {"place","cut"} ->
        IF Bug = op THEN (w \div 2)..(w - 1) ELSE Right(w)..(w \div 2 - 1)
    [] op = "apply" -> IF Bug = "apply" THEN (w \div 2)..(w - 1) ELSE (w \div 4)..(w \div 2 - 1)
    [] op = "allow" -> IF w < 30 THEN (w - 12)..(w - 7)
                        ELSE ((3 * w) \div 5)..((4 * w) \div 5 - 1)
    [] op \in {"withdraw","withdrawOnly"} ->
        IF w < 30 THEN (w - 6)..(w - 1)
        ELSE IF op = "withdraw" THEN ((4 * w) \div 5)..(w - 1) ELSE ((3 * w) \div 4)..(w - 1)
    [] op \in Consents -> Grant(w,op)
    [] op = "start" -> Boundary(w,flow,1)..(w - 1)
    [] op = "stop" -> (w - 6)..(w - 1)
    [] op = "scroll" -> (IF w < 30 THEN 10 ELSE w \div 2)..(w - 1)
    [] op \in Menus -> {w \div 2 - 1, w \div 2}
    [] op = "applyPath" -> IF w < 30 THEN (w \div 4)..(w \div 2 - 1)
                           ELSE (w \div 5)..((2 * w) \div 5 - 1)
    [] op \in Decisions -> IF op = "saveOpen" \/ (op = "saveQuit" /\ Bug # "saveRight")
                            THEN 0..(w \div 2 - 1) ELSE (w \div 2)..(w - 1)
    [] op = "saveKey" -> ((2 * w) \div 3)..(w - 1)

VARIABLES origin, cols, mobile, x, y, phase, change, grab, sent
anchor == <<origin, cols, mobile, x, y>>
vars == <<anchor, phase, change, grab, sent>>

\* Start immediately after Down. The effect is measured at dispatch.
Init ==
    /\ origin \in Origins /\ cols \in Widths
    /\ mobile \in IF origin \in Returning \cup {"start","saveKey"} THEN BOOLEAN ELSE {FALSE}
    /\ x \in Cells(origin,cols,mobile) /\ y \in Rows(origin,cols)
    /\ phase = "held" /\ change = "-" /\ grab = origin /\ sent = "-"

\* One disturbance during the first contact. A return after dragging
\* away or a resize may leave the same semantic action at release.
Interrupt(event) ==
    /\ phase = "held" /\ change = "-"
    /\ event = "finish" => origin = "stop"
    /\ event = "retarget" => origin \in {"scroll","saveQuit","saveOpen","discardQuit","discardOpen"}
    /\ change' = event
    /\ grab' = IF event \in {"drag","resize"} /\ Bug # event THEN "-" ELSE grab
    /\ UNCHANGED <<anchor,phase,sent>>

Choice ==
    CASE origin = "quit" -> IF x < cols \div 2 THEN "saveQuit" ELSE "discardQuit"
    [] origin \in {"open","applyPath"} -> IF x < cols \div 2 THEN "saveOpen" ELSE "discardOpen"
    [] origin = "stopQuit" -> IF x < cols \div 2 THEN "-" ELSE "endQuit"
    [] origin = "deleteKey" -> IF x < cols \div 2 THEN "-" ELSE "removeKey"

UnderFinger ==
    CASE change = "finish" -> "header"
    [] change = "resize" /\ origin \in Consents -> "-"
    [] change = "retarget" ->
        (CASE origin = "scroll" -> "grant" [] origin = "saveQuit" -> "discardQuit"
         [] origin = "saveOpen" -> "discardOpen" [] origin = "discardQuit" -> "saveQuit"
         [] origin = "discardOpen" -> "saveOpen")
    [] OTHER -> origin

Release ==
    /\ phase = "held"
    /\ sent' = IF change = "-" /\ Bug = "drop" THEN "-"
               ELSE IF grab = UnderFinger \/ (Bug = change /\ change \in {"finish","retarget"})
                    THEN UnderFinger ELSE "-"
    /\ phase' = IF change = "-" THEN "gap" ELSE "done"
    /\ grab' = "-" /\ UNCHANGED <<anchor,change>>

\* The first gesture has ended. Hit-test the next Down independently.
Between(event) ==
    /\ phase = "gap" /\ change = "-"
    /\ CASE event = "ended" -> origin \in {"start","stop"}
       [] event = "wider" -> origin \in Questions /\ cols = 22
       [] event = "failed" -> origin \in Fallible
    /\ change' = event /\ UNCHANGED <<anchor,phase,grab,sent>>

\* One positive control exits the no-intervening-command contract. Opening
\* the finished result then going Back must restore a deliberate new launch.
Inspect ==
    /\ phase = "gap" /\ change = "ended" /\ origin = "start"
    /\ phase' = "reading" /\ UNCHANGED <<anchor,change,grab,sent>>
Leave ==
    /\ phase = "reading" /\ phase' = "gap" /\ change' = "viewed"
    /\ UNCHANGED <<anchor,grab,sent>>

Canvas ==
    IF x >= Boundary(cols,mobile,1) THEN "run"
    ELSE IF x >= Boundary(cols,mobile,2) THEN "save" ELSE "-"

\* '-' combines targets that cannot authorize, save, or launch work.
Question ==
    LET decision == IF origin = "allow" THEN "grant" ELSE "revoke"
        nextWidth == IF change = "wider" THEN 38 ELSE cols
        armed == change # "wider" \/ Bug = "carry"
        overlap == Bug = origin /\ origin \in {"allow","withdraw"}
    IN IF armed /\ (overlap \/ x \in Grant(nextWidth,decision)) THEN decision ELSE "-"

\* Only the two top rows of a confirmation can commit. On a failed
\* Save and quit the original canvas may still have a live Stop.
Ask ==
    CASE Bug = "list" /\ origin \in Menus /\ y \in 4..5 ->
        (CASE origin = "quit" -> "saveQuit" [] origin = "stopQuit" -> "endQuit"
         [] origin = "open" -> "saveOpen" [] origin = "deleteKey" -> "removeKey")
    [] Bug = "quitRows" /\ origin = "quit" /\ y \in 6..7 -> "discardQuit"
    [] Bug = "openRows" /\ origin = "open" /\ y \in 6..7 -> "discardOpen"
    [] Bug = "path" /\ y >= Height(cols) - 2 -> Choice
    [] y \in {0,1} -> Choice
    [] OTHER -> "-"
Decided ==
    CASE change = "failed" /\ Bug = "armed" -> origin
    [] change = "failed" /\ origin = "saveQuit" /\ y = 0 /\ x >= cols - 6 -> "stop"
    [] OTHER -> "-"
After ==
    CASE origin \in Returning -> Canvas
    [] origin \in Questions -> Question
    [] origin \in Consents -> IF Bug = "sticky" THEN origin ELSE "-"
    [] origin \in Requests -> Ask
    [] origin \in Decisions -> Decided
    [] origin = "saveKey" -> IF Bug = "receipt" /\ change = "-" THEN Canvas ELSE "-"
    [] origin = "start" ->
        (CASE change = "viewed" -> IF Bug = "stuck" THEN "view" ELSE "run"
         [] change \in {"ended","during"} -> IF Bug = "completed" THEN "run" ELSE "view"
         [] OTHER -> IF Bug = "active" THEN "stop" ELSE "view")
    [] origin = "stop" -> IF change \notin {"ended","during"} THEN "stop"
                          ELSE IF Bug = "shared" THEN "run" ELSE "-"
    [] OTHER -> "-"
RepeatDown ==
    /\ phase = "gap" /\ phase' = "repeat" /\ grab' = After
    /\ UNCHANGED <<anchor,change,sent>>
Complete ==
    /\ phase = "repeat" /\ change = "-" /\ origin \in {"start","stop"}
    /\ change' = "during"
    /\ UNCHANGED <<anchor,phase,grab,sent>>
RepeatUp ==
    /\ phase = "repeat" /\ phase' = "done" /\ grab' = "-"
    /\ sent' = IF grab = After \/ Bug = "late" THEN grab ELSE "-"
    /\ UNCHANGED <<anchor,change>>

Key == origin \o "/" \o ToString(cols) \o (IF mobile THEN "/flow/" ELSE "/canvas/")
       \o ToString(x) \o "/" \o ToString(y) \o "/" \o phase \o "/" \o change \o "/" \o grab \o "/" \o sent
Log(step) == IF Bug = "none" THEN PrintT(<<Key,step,Key'>>) ELSE TRUE
Advance ==
    \/ Release /\ Log("up")
    \/ Leave /\ Log("back")
    \/ RepeatDown /\ Log("down")
    \/ RepeatUp /\ Log("repeatUp")
Next ==
    \/ Advance
    \/ Inspect /\ Log("inspect")
    \/ Complete /\ Log("complete")
    \/ \E v \in {"drag","resize","retarget","finish"} : Interrupt(v) /\ Log(v)
    \/ \E v \in {"ended","wider","failed"} : Between(v) /\ Log(v)
    \/ phase = "done" /\ UNCHANGED vars
Spec == Init /\ [][Next]_vars /\ WF_vars(Advance)
Settles == <>[](phase = "done")

Works == phase = "gap" => sent = origin
Cancelled == phase = "done" /\ change \in {"drag","resize","retarget","finish"} => sent = "-"
NoFallthrough == phase = "done" /\ origin \in Returning => sent \notin {"save","run"}
Separate == phase = "done" /\ origin \in Questions => sent \notin Consents
Disarmed == phase = "done" /\ origin \in Consents => sent \notin Consents
NoDisposition == phase = "done" /\ origin \in Requests => sent = "-"
NoRepeat == phase = "done" /\ origin \in Decisions \cup {"saveKey"} => sent = "-"
NoRun == phase = "done" /\ change # "viewed" => sent # "run"

NoRestart == phase = "done" /\ change \in {"-","ended","during"} /\ origin \in {"start","stop"}
             => sent = (IF origin = "start" THEN "view" ELSE IF change = "-" THEN "stop" ELSE "-")
Rearmed == phase = "done" /\ change = "viewed" => sent = "run"

\* Deliberately false after an explicit inspection and return to canvas.
Forever == phase = "done" /\ origin = "start" => sent # "run"
=============================================================================
