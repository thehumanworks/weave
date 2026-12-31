--------------------------- MODULE Reflow ------------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Fault
ASSUME Fault \in {"none","flow","save","canvas","held","boardHeld","restore","capture",
    "start","end","once","drag","wheel","hover","up","key","paste",
    "all","column","row","shortcut"}

\* A 2 x 2 patch lies on one button in each tested layout. Addresses 1,2
\* are on the top footer row and 3,4 are on the bottom. The oracle checks
\* this geometric reduction separately, at every one of the four cells.
Cells == 1..4
Widths == <<48,80,124>>
Smaller == <<22,38,48>>
X == <<18,29,46>>
Column(p) == (p - 1) % 2
Row(p) == (p - 1) \div 2
Same(a,b) == a = b
    \/ (a # 0 /\ Fault = "column" /\ Column(a) = Column(b))
    \/ (a # 0 /\ Fault = "row" /\ Row(a) = Row(b))

VARIABLES layout, small, page, origin, finish, locked, grip, marked, moved, ticket, violation
state == <<layout,small,page,origin,finish,locked,grip>>
vars == <<state,marked,moved,ticket,violation>>
Width == IF small THEN Smaller[layout] ELSE Widths[layout]
Flow == layout # 3
Edge(i) ==
    IF Flow /\ Width < 30 THEN
        LET arrow == Width \div 8
        IN 2*arrow + (((i-2)*(Width-2*arrow)) \div 4)
    ELSE (i*Width) \div (IF Flow \/ Width >= 68 THEN 7 ELSE 6)
Hit(p) ==
    LET x == X[layout]+Column(p)
        n == IF (Flow /\ Width < 30) \/ (~Flow /\ Width < 68) THEN 6 ELSE 7
    IN CASE page = "edit" /\ x >= Width \div 4 /\ x < Width \div 2 -> "apply"
       [] page = "edit" -> "copy"
       [] x >= Edge(n-1) -> "run"
       [] x >= Edge(n-2) -> "save"
       [] OTHER -> IF Flow THEN "add" ELSE "wire"
KeyAction == IF page = "edit" THEN "apply" ELSE IF layout = 2 THEN "save" ELSE "run"

\* Start with one acknowledged press on Apply. The first release can
\* still be pending when the first resize arrives.
Init ==
    /\ layout \in CASE Fault = "save" -> {2} [] Fault \in {"canvas","boardHeld"} -> {3}
                  [] Fault = "none" -> 1..3 [] OTHER -> {1}
    /\ small = FALSE /\ page = "edit"
    /\ origin = 1 /\ finish = 0 /\ locked = FALSE /\ grip = "apply"
    /\ marked = {1} /\ moved = FALSE /\ ticket = TRUE /\ violation = "-"

\* Operator contract. Retain exactly the addressed set from the latest
\* gesture. An accepted press is a new gesture. A change of dimensions
\* makes every point from the previous gesture unavailable.
Typing(k) == k \in {"key","paste","shortcut"}
Fresh(k,p) == k = "down" /\ ~(moved /\ p \in marked)
Monitor(k,p) ==
    /\ marked' = CASE Typing(k) -> {}
                  [] Fresh(k,p) -> {p}
                  [] k = "up" /\ ticket -> marked \cup {p}
                  [] OTHER -> marked
    /\ moved' = CASE Typing(k) \/ Fresh(k,p) -> FALSE
                 [] k = "resize" -> marked # {}
                 [] OTHER -> moved
    /\ ticket' = IF k \in {"hover","inside"} THEN ticket ELSE Fresh(k,p)

\* Implementation. Resize both invalidates the active capture and guards
\* the remembered endpoints. Hover and drag inside the button are inert.
Deny(p) == locked /\
    CASE Fault \in {"flow","save","canvas"} /\ page = "board" -> FALSE
    [] Fault = "all" -> TRUE
    [] OTHER -> ((Fault # "start" \/ finish = 0) /\ Same(origin,p))
                \/ (Fault # "end" /\ Same(finish,p))
Action(k,p) ==
    CASE k = "shortcut" -> IF Fault = "shortcut" /\ locked THEN "-" ELSE KeyAction
    [] k = "down" -> IF Deny(p) THEN "block" ELSE "press"
    [] k = "up" /\ grip = Hit(p) -> grip
    [] OTHER -> "-"
Advance(k,p,op) ==
    /\ UNCHANGED layout
    /\ small' = IF k = "resize" THEN ~small ELSE small
    /\ page' = CASE op = "apply" -> "board"
                [] op \in {"copy","add","wire","run","save"} -> op
                [] OTHER -> page
    /\ grip' = CASE op = "press" -> Hit(p)
                [] k \in {"inside","hover"} \/ (k = "resize" /\ Fault = "capture") -> grip
                [] OTHER -> "-"
    /\ LET clear == Typing(k) /\ Fault # k
       IN /\ origin' = CASE clear -> 0 [] op = "press" -> p [] OTHER -> origin
          /\ finish' = CASE clear \/ op = "press" -> 0
                       [] k = "up" /\ op # "-" -> p
                       [] OTHER -> finish
          /\ locked' = CASE k = "resize" -> origin # 0
                              /\ ~(finish = 0 /\ (Fault = "held" \/
                                    (Fault = "boardHeld" /\ page = "board")))
                              /\ ~(Fault = "restore" /\ small)
                       [] clear \/ op = "press" -> FALSE
                       [] Fault = "once" /\ op = "block" -> FALSE
                       [] Fault = k /\ k \in {"hover","drag","wheel","up"} -> FALSE
                       [] OTHER -> locked

Audit(k,op) ==
    CASE k = "up" /\ op # "-" /\ ~ticket -> "repeat"
    [] k = "up" /\ ticket /\ op = "-" -> "stranded"
    [] k = "shortcut" /\ op # KeyAction -> "shortcut"
    [] OTHER -> "-"
Pending == page \in {"edit","board"}
Input(k,p) ==
    /\ Pending
    /\ LET op == Action(k,p)
           reason == Audit(k,op)
       IN /\ Monitor(k,p) /\ Advance(k,p,op)
          /\ violation' = IF reason = "-" THEN "-" ELSE reason \o "/" \o op
          /\ IF Fault = "none" THEN PrintT(<<state,k,p,op,state'>>) ELSE TRUE
Lift == \E p \in Cells : Input("up",p)
Others == {"resize","hover","inside","drag","wheel","key","paste","shortcut"}
Next ==
    \/ \E p \in Cells : Input("down",p)
    \/ Lift
    \/ \E k \in Others : Input(k,0)
    \/ ~Pending /\ UNCHANGED vars
Spec == Init /\ [][Next]_vars /\ WF_vars(Lift)
Safe == violation = "-"
Released == (grip # "-") ~> (grip = "-")
\* Deliberately false. A deliberate new tap after a resize can run.
NoFreshTap == ~(layout = 1 /\ small /\ page = "run" /\ origin = 3 /\ finish = 3)
=============================================================================
