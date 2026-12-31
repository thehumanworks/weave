----------------------------- MODULE Combine --------------------------------
EXTENDS Naturals, Sequences, TLC

CONSTANT Fault
ASSUME Fault \in {"none","bytes","missing","invalid","conflict","path","draft",
    "busy","revive","applyWrite","applyLoss","undoLoss","staleSave","writeLoss",
    "flush","undo","deep","branch","after","blocked","stall","lostBase","delete","rename","early",
    "staleGraph","cleanArchive"}

VARIABLES page, disk, context, reviewed, spent, trail, cursor, expected, saved, violation
state == <<page,disk,context,reviewed,spent,trail,cursor,expected,saved>>
vars == <<state,violation>>

\* D and Dw decode to the same graph. X is a competing trigger edit.
Good == {"D","Dw"}
Files == Good \cup {"X","missing","invalid"}
Perturb == {"same","path","draft","busy"}
Start == << <<"O",0>>, <<"L",0>> >>
Merged == Append(Start,<<"M",1>>)
Graph(bytes) == IF bytes = "Dw" THEN "D" ELSE bytes
Init ==
    /\ context = "same" /\ reviewed = "-" /\ spent = FALSE /\ violation = "-"
    /\ \/ /\ page = "board" /\ disk \in Good /\ trail = Start /\ cursor = 2
          /\ expected = "O" /\ saved = "O"
       \* After a whitespace-only peer change, Combine and Save can leave
       \* identical graph bytes on opposite sides of an undo boundary.
       \/ /\ page = "editor" /\ disk = "L" /\ trail = Append(Start,<<"L",1>>)
          /\ cursor = 3 /\ expected = "L" /\ saved = "L"

\* One disjoint change on each side. Only the original path and draft
\* can open this particular review. Perturbations model an intervening
\* selection change, edit or worker start, including just before Apply.
Before == page \in {"board","compare","armed","refused"}
Current == context = "same" /\ disk = reviewed
Accept ==
    CASE Fault \in {"path","draft","busy"} -> disk = reviewed /\ context \in {"same",Fault}
    [] Fault = "bytes" -> context = "same" /\ disk \in Good
    [] Fault \in {"missing","invalid"} -> context = "same" /\ disk \in {reviewed,Fault}
    [] OTHER -> Current

FinishKeys == {"commit","fail","sync"}
\* Remember whether the initial comparison would have passed. Only the
\* later comparison under the lock is authoritative.
Waiting == page \in {"saving","diverged"}
Here == trail[cursor]
Body == Here[1]
Archived == Here[2] = 0 /\ expected # "O"
Dirty == Body # saved \/ (Archived /\ Fault # "cleanArchive")
\* With the old ancestor O, only the peer added a card. Wrongly using
\* the live D ancestor instead would make L look like a card deletion.
Base == IF Archived /\ Fault # "lostBase" THEN "O" ELSE expected
Candidate == IF Base = "O" THEN "M" ELSE "L"
ReturnPage == IF expected = "O" THEN "board" ELSE "editor"
Extra == {"O+","L+","M+"}
Keys ==
    CASE page = "board" -> {"compare","m","y"}
    [] page = "compare" -> {"back","m","y"}
    [] page = "armed" -> {"back","y","encodeFail"}
    [] page = "refused" -> {"back","m","y"}
    [] Waiting -> IF Fault = "stall" THEN {} ELSE FinishKeys
    [] OTHER -> {"undo","redo","save","q"} \cup (IF Body \in Extra THEN {} ELSE {"edit"})
        \cup (IF Archived THEN {"rename","delete"} ELSE {})
        \cup (IF Body = "L" /\ disk \in Good THEN {"compare"} ELSE {})
Inputs == IF expected = "L" THEN {"undo","redo","q"}
          ELSE Keys \cup Files \cup (IF Before THEN Perturb ELSE {"M","M+"})

\* Snapshots share an identity within a branch. The current document
\* advances its comparison bytes on rename, even on a later sync error.
CanSave ==
    CASE Fault = "undo" /\ Body = "L" -> TRUE
    [] Fault = "deep" /\ Body = "O" -> TRUE
    [] Fault = "branch" /\ Body \in {"O+","L+"} -> TRUE
    [] Fault = "after" /\ expected = "M" /\ Body = "L" -> TRUE
    [] Fault = "blocked" /\ Body = "M" /\ expected = "M+" -> FALSE
    [] OTHER -> Here[2] = 1

Dispatch(k) ==
    CASE k \in Files \cup {"M","M+"} -> "disk"
    [] k \in Perturb -> "context"
    [] k = "compare" -> IF context = "same" /\ disk \in Good \cup {"X"} THEN "inspect" ELSE "reject"
    [] k = "back" -> "close"
    [] k = "m" /\ page = "compare" ->
        IF ~Current /\ Fault # "early" THEN "reject"
        ELSE IF reviewed \in Good \/ Fault = "conflict" THEN "arm" ELSE "-"
    [] k = "y" /\ page = "armed" -> IF Accept THEN "apply" ELSE "reject"
    [] k = "encodeFail" -> "reject"
    [] k = "undo" /\ cursor > 1 -> "undo"
    [] k = "redo" /\ cursor < Len(trail) -> "redo"
    [] k = "edit" -> "edit"
    [] k = "q" -> IF Dirty THEN "ask" ELSE "quit"
    [] k = "save" -> IF CanSave THEN "wait" ELSE "refuse"
    [] k \in {"rename","delete"} -> IF Fault = k THEN k ELSE "refuse"
    [] k \in FinishKeys ->
        IF k = "fail" \/ (disk # expected /\ ~(Fault = "staleSave" /\ page = "saving"))
        THEN "refuse" ELSE "publish"
    [] OTHER -> "-"

Step(k,op) ==
    /\ LET revive == Fault = "revive" /\ page = "armed" /\ op = "reject" /\ ~Current
       IN /\ page' = CASE op = "inspect" -> "compare"
                      [] op = "arm" \/ revive -> "armed"
                      [] op = "reject" /\ page \in {"armed","compare"} -> "refused"
                      [] op \in {"reject","close"} -> ReturnPage
                      [] op = "wait" -> IF disk = expected THEN "saving" ELSE "diverged"
                      [] op \in {"publish","refuse","apply"} -> "editor"
                      [] OTHER -> page
          /\ spent' = (revive \/ (spent /\ page' = "armed"))
    /\ reviewed' = CASE op = "inspect" -> disk
                   [] page' \in {"compare","armed"} -> reviewed
                   [] OTHER -> "-"
    /\ context' = CASE op = "context" -> k [] op = "close" -> "same" [] OTHER -> context
    /\ disk' = CASE op = "disk" -> k
              [] op = "publish" -> Body
              [] op = "apply" /\ Fault = "applyWrite" -> "M"
              [] OTHER -> disk
    /\ expected' = CASE op = "apply" -> reviewed
                   [] op = "publish" /\ ~(Fault = "flush" /\ k = "sync") -> Body
                   [] OTHER -> expected
    /\ saved' = CASE op = "apply" -> Graph(reviewed)
                [] op = "publish" /\ ~(Fault = "staleGraph" /\ k = "sync") -> Body
                [] OTHER -> saved
    /\ trail' = CASE op = "apply" /\ Fault = "undoLoss" -> << <<"M",1>> >>
                [] op = "apply" -> Append(SubSeq(trail,1,cursor),<<Candidate,1>>)
                [] op = "edit" -> Append(SubSeq(trail,1,cursor),<<Body \o "+",Here[2]>>)
                [] k = "encodeFail" /\ Fault = "applyLoss" -> << <<"O",0>> >>
                [] k = "fail" /\ Fault = "writeLoss" -> <<Here>>
                [] OTHER -> trail
    /\ cursor' = CASE op = "undo" -> cursor-1
                 [] op = "redo" -> cursor+1
                 [] op \in {"edit","apply"} \/ trail' # trail -> Len(trail')
                 [] OTHER -> cursor

\* Check the actual graph and its disk contribution independently of
\* the generation used by the editor to permit a save.
Integrated == Body \in {"M","M+"}
Audit(k,op) ==
    CASE op = "apply" /\ spent -> "revived"
    [] op = "apply" /\ ~(page = "armed" /\ reviewed \in Good /\ Current) -> "unreviewed"
    [] op = "arm" /\ reviewed \notin Good -> "conflict"
    [] op = "arm" /\ ~Current -> "stale"
    [] op = "apply" /\ Archived /\ trail' # Merged -> "ancestor"
    [] op = "apply" /\ <<trail',cursor',expected'>> # <<Merged,3,disk>> -> "history"
    [] op \notin {"disk","publish"} /\ disk' # disk -> "premature"
    [] op = "publish" /\ ~Integrated -> "lost"
    [] op \in {"rename","delete"} /\ ~Integrated -> "archived"
    [] op = "publish" /\ disk # expected -> "stale"
    [] op = "publish" /\ (expected' # disk' \/ disk' # Body) -> "published"
    [] op = "quit" /\ Archived -> "archive"
    [] op = "quit" /\ Body # Graph(expected) -> "dirty"
    [] op = "refuse" /\ k = "save" /\ Integrated -> "blocked"
    [] op \in {"reject","refuse","close"} /\ <<trail',cursor',expected'>> # <<trail,cursor,expected>> -> "loss"
    [] OTHER -> "-"

Run(k,emit) ==
    LET op == Dispatch(k)
    IN /\ Step(k,op)
       /\ LET v == Audit(k,op)
          IN violation' = IF v = "-" THEN "-" ELSE v \o "/" \o k \o "/" \o op
       /\ IF emit THEN PrintT(<<state,k,op,state'>>) ELSE TRUE
Next == \E k \in Inputs : Run(k,Fault = "none")
Finish == Waiting /\ Fault # "stall" /\ (\E k \in FinishKeys : Run(k,FALSE))
Spec == Init /\ [][Next]_vars /\ WF_vars(Finish)
Safe == violation = "-"
Settles == Waiting ~> (page = "editor")
===============================================================================
