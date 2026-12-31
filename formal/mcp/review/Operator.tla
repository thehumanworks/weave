--------------------------- MODULE Operator --------------------------------
EXTENDS TLC, Sequences

CONSTANT Bug
Local == {"dirty", "editor", "bytes", "workspace"}
Journal == {"revision", "evidence"}
Store == {"expiry", "retired", "payload", "bit", "version"}
ASSUME Bug \in Local \cup Journal \cup Store \cup
    {"none", "foreign", "openRow", "openVersion", "writeRow", "carry", "failed", "tap", "block",
     "launch", "echo", "use"}

\* The first two rows are an edit (or start) and a repair. A third
\* ticket belongs to another selection. 'head' is current store order,
\* 'screen' records the last list actually rendered to the operator.
VARIABLES head, screen, phase, ticket, prior, intent, repeated, fault, changed, effect
detail == <<ticket, prior, intent, repeated>>
result == <<changed, effect>>
vars == <<head, screen, phase, detail, fault, result>>
Empty == <<"-", "-", "-", FALSE>>
Init ==
    /\ head = "edit" /\ screen = "first" /\ phase = "list"
    /\ ticket = "-" /\ prior = "-" /\ intent = "-" /\ repeated = FALSE
    /\ fault = "-" /\ changed = "-" /\ effect = "-"

Visible == IF screen = "moved" THEN "repair" ELSE "edit"
Browsing == phase \in {"list", "detail", "ask"}
Response == phase \in {"reply", "offline", "echo"}
Authorized == changed # "-" /\ intent = "grant"
Reorder ==
    /\ head = "edit" /\ (Browsing \/ phase = "wait")
    /\ head' = "repair"
    /\ UNCHANGED <<screen, phase, detail, fault, result>>
Refresh(failed) ==
    /\ Browsing /\ screen = "first" /\ fault = "-"
    /\ screen' = IF failed THEN "empty" ELSE IF head = "edit" THEN "same" ELSE "moved"
    /\ IF phase = "ask" /\ ((~failed /\ Bug = "carry" /\ head # ticket)
                           \/ (failed /\ Bug = "failed"))
       THEN /\ phase' = "ask" /\ ticket' = IF failed THEN ticket ELSE head
            /\ UNCHANGED <<prior, intent, repeated>>
       ELSE /\ phase' = IF failed THEN "offline" ELSE "list"
            /\ ticket' = "-" /\ prior' = "-"
            /\ intent' = "-" /\ repeated' = FALSE
    /\ UNCHANGED <<head, fault, result>>
Open(status) ==
    /\ phase = "list"
    /\ IF fault = "version" /\ Bug # "openVersion"
       THEN /\ phase' = "done" /\ UNCHANGED <<ticket, prior>>
       ELSE /\ phase' = "detail" /\ prior' = status
            /\ ticket' = CASE Bug = "foreign" -> "outside"
                           [] Bug = "openRow" -> head
                           [] OTHER -> Visible
    /\ UNCHANGED <<head, screen, intent, repeated, fault, result>>
Arm(choice) ==
    /\ phase = "detail" /\ phase' = "ask"
    /\ (choice = "withdraw" \/ prior = "pending")
    /\ intent' = choice
    /\ UNCHANGED <<head, screen, ticket, prior, repeated, fault, result>>
Again ==
    /\ phase = "ask" /\ ~repeated /\ repeated' = TRUE
    /\ phase' = IF Bug = "tap" THEN "wait" ELSE "ask"
    /\ UNCHANGED <<head, screen, ticket, prior, intent, fault, result>>
Cancel ==
    /\ Browsing /\ phase' = "done"
    /\ UNCHANGED <<head, screen, detail, fault, result>>

\* One independent perturbation. A new version can replace the listed
\* record before opening or before committing. Dirty state can already
\* exist at entry. The UI cannot edit its draft during a blocking call.
\* Workspace denotes the identity observed by the calling interface.
Disturb(what) ==
    /\ fault = "-" /\ fault' = what
    /\ (phase \in {"detail", "ask", "wait"} \/ (Response /\ Authorized)
        \/ (phase = "list" /\ what = "version"))
    /\ (what = "version" => ~Response)
    /\ (what = "bit" => prior = "pending" /\ ~Response)
    /\ (what \in {"dirty", "editor"} => phase \in {"detail", "ask"})
    /\ (what = "workspace" => phase # "wait")
    /\ (what \in Journal => ticket = "repair")
    /\ UNCHANGED <<head, screen, phase, detail, result>>

\* The final confirmation checks the review. The private store may have
\* a lock wait. Only the ticket comparison is atomic with publication.
Confirm ==
    /\ phase = "ask"
    /\ LET stale == fault \in Local \cup Journal
           requireFresh == intent = "grant" \/ Bug = "block" \/ fault = "workspace"
       IN phase' = IF stale /\ requireFresh /\ Bug # fault THEN "reply" ELSE "wait"
    /\ UNCHANGED <<head, screen, detail, fault, result>>
Publish ==
    /\ phase = "wait" /\ phase' = "reply"
    /\ changed' = IF fault \in Store /\ (Bug # fault \/ (fault = "bit" /\ intent = "grant")) THEN "-"
                  ELSE IF Bug = "writeRow" THEN head ELSE ticket
    /\ effect' = IF Bug = "launch" /\ intent = "grant" THEN ticket ELSE "-"
    /\ UNCHANGED <<head, screen, detail, fault>>
Echo ==
    /\ phase \in {"reply", "offline"} /\ phase' = "echo"
    /\ effect' = IF Bug = "echo" THEN ticket ELSE effect
    /\ UNCHANGED <<head, screen, detail, fault, changed>>

\* A separate caller tries the new grant. A saved repair uses its run
\* snapshot even when the current file has since changed.
Finish ==
    /\ Response /\ phase' = "done"
    /\ LET stale == fault \in Store \cup Journal \/ fault = "workspace"
                    \/ (fault = "bytes" /\ ticket = "edit")
       IN effect' = IF Authorized /\ (~stale \/ Bug = "use") THEN changed ELSE "-"
    /\ UNCHANGED <<head, screen, detail, fault, changed>>

Key == head \o "/" \o screen \o "/" \o phase \o "/" \o ticket \o "/" \o prior
       \o "/" \o intent \o (IF repeated THEN "+" ELSE "-")
       \o "/" \o fault \o "/" \o changed \o "/" \o effect
Emit(label) == IF Bug = "none" THEN PrintT(<<Key, label, Key'>>) ELSE TRUE

Progress ==
    \/ Cancel /\ Emit("cancel")
    \/ \E s \in {"pending", "approved"} : Open(s) /\ Emit(s)
    \/ \E a \in {"grant", "withdraw"} : Arm(a) /\ Emit(a)
    \/ Confirm /\ Emit("confirm")
    \/ Publish /\ Emit("publish")
    \/ Finish /\ Emit("finish")
Next ==
    \/ Progress
    \/ Reorder /\ Emit("reorder")
    \/ Refresh(FALSE) /\ Emit("refresh")
    \/ Refresh(TRUE) /\ Emit("failed")
    \/ Again /\ Emit("again")
    \/ Echo /\ Emit("echo")
    \/ \E name \in Local \cup Journal \cup Store : Disturb(name) /\ Emit(name)
    \/ phase = "done" /\ UNCHANGED vars
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[](phase = "done")

Scoped == ticket \in {"-", Visible}
Listed == [][phase = "list" /\ phase' = "detail" => fault = "-"]_vars
Selected == changed \in {"-", ticket}
Disarmed == [][screen' # screen =>
               detail' = Empty /\ phase' = (IF screen' = "empty" THEN "offline" ELSE "list")]_vars
Separate == [][~repeated /\ repeated' => UNCHANGED <<phase, result>>]_vars
Fresh == [][phase = "ask" /\ phase' = "wait" =>
             fault # "workspace" /\ (intent = "withdraw" \/ fault \notin Local \cup Journal)]_vars
Withdrawable == [][phase = "ask" /\ intent = "withdraw" /\ phase' = "reply"
                   => fault = "workspace"]_vars
Compared == [][changed' # changed => phase = "wait" /\ fault \notin Store]_vars
NoDispatch == [][effect' # effect => Response /\ phase' = "done" /\ Authorized]_vars
Rechecked == [][effect' # effect => fault = "-" \/ (ticket = "repair" /\ fault = "bytes")]_vars

\* Deliberately false. A human can save during the wait for the store.
NoLateSave == [][changed' # changed /\ intent = "grant" /\ ticket = "edit"
                 => fault # "bytes"]_vars
=============================================================================
