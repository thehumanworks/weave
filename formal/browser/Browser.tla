----------------------------- MODULE Browser -----------------------------
CONSTANT Bug
ASSUME Bug \in {"none", "enter", "stale", "unlock", "replace", "discard", "dirty", "revert", "copy"}

Names == {"A", "B"}
Images == {"old", "edit", "blank"}
Entries == Images \cup {"absent", "invalid"}
Operations == {"Open", "New", "Copy", "Save", "Rename", "Delete"}
Doc(p, b, d) == [path |-> p, base |-> b, draft |-> d]
Idle == [step |-> "idle", op |-> "none", confirmed |-> FALSE]

VARIABLES files, doc, ui
vars == <<files, doc, ui>>
src == doc.path
dst == IF src = "A" THEN "B" ELSE "A"
dirty == doc.draft # (IF doc.base = "absent" THEN "blank" ELSE doc.base)
needsConsent == ui.op = "Delete" \/ (dirty /\ ui.op \in {"Open", "New"})

Init ==
    /\ files \in [Names -> Entries]
    /\ files["A"] \in {"old", "absent"}
    /\ doc = Doc("A", files["A"], IF files["A"] = "old" THEN "old" ELSE "blank")
    /\ ui = Idle

Edit ==
    /\ ui = Idle
    /\ doc' = [doc EXCEPT !.draft = "edit"]
    /\ UNCHANGED <<files, ui>>

Request(op) ==
    /\ ui = Idle
    /\ op \in {"Rename", "Delete"} => doc.base # "absent"
    /\ ui' = [step |-> "review", op |-> op, confirmed |-> FALSE]
    /\ UNCHANGED <<files, doc>>

\* Default Enter on a destructive prompt takes Back (Cancel). Editing is
\* modal, but another process can change the reviewed path at any time.
Proceed(explicit) ==
    /\ ui.step = "review"
    /\ ~needsConsent \/ explicit \/ (Bug = "enter" /\ ui.op = "Delete")
    /\ ui' = [ui EXCEPT !.step = "ready", !.confirmed = explicit]
    /\ UNCHANGED <<files, doc>>

\* Cancellation, failed load, conflict or any other prepublication error.
Cancel ==
    /\ ui.step \in {"review", "ready", "locked"}
    /\ ui' = Idle
    /\ doc' = IF Bug = "discard" /\ ui.step = "ready" /\ ui.op = "Open" /\ dirty
                   /\ files[dst] = "invalid" /\ doc.base \in Images
              THEN [doc EXCEPT !.draft = "blank"] ELSE doc
    /\ UNCHANGED files

Open ==
    /\ ui.step = "ready" /\ ui.op = "Open"
    /\ files[dst] \in Images
    /\ doc' = Doc(dst, files[dst], files[dst])
    /\ ui' = Idle
    /\ UNCHANGED files

\* Lock both parents for a move. Copy can rescue a stale draft. Save
\* compares against absence too when this draft was never published.
parents == CASE ui.op = "Rename" -> Names
             [] ui.op \in {"New", "Copy"} /\ ui.step = "locked" -> {dst}
             [] OTHER -> {src}

Compare ==
    /\ ui.step = "ready" /\ ui.op # "Open"
    /\ ui.op \in {"Save", "Rename", "Delete"} =>
         (files[src] = doc.base \/ (Bug = "stale" /\ ui.op = "Delete"))
    /\ ui' = [ui EXCEPT !.step = "locked"]
    /\ UNCHANGED <<files, doc>>

\* Abstract a competing lock holder's publication or unlink. Even
\* malformed JSON occupies a name. Equal bytes are the same revision.
Peer(p) ==
    /\ ui.step \notin {"locked", "visible"} \/ p \notin parents
       \/ (Bug = "unlock" /\ ui.op = "Rename")
    /\ \E b \in Entries : files' = [files EXCEPT ![p] = b]
    /\ UNCHANGED <<ui, doc>>

Publish ==
    /\ ui.step = "locked"
    /\ ui.op \in {"Rename", "New", "Copy"} =>
         (files[dst] = "absent" \/ (Bug = "replace" /\ ui.op = "Rename"))
    /\ CASE ui.op = "Rename" ->
               /\ files[src] \in Images
               /\ files' = [files EXCEPT ![src] = "absent", ![dst] = files[src]]
               /\ doc' = Doc(dst, doc.base, IF Bug = "dirty" THEN doc.base ELSE doc.draft)
         [] ui.op = "Delete" ->
               /\ files[src] \in Images
               /\ files' = [files EXCEPT ![src] = "absent"]
               /\ doc' = Doc(src, "absent", "blank")
         [] OTHER ->
               LET path == IF ui.op = "Save" THEN src ELSE dst
                   bytes == CASE ui.op = "New" -> "blank"
                              [] ui.op = "Copy" /\ Bug = "copy" /\ dirty
                                 /\ files[src] \in Images /\ files[src] # doc.base -> files[src]
                              [] OTHER -> doc.draft
               IN /\ files' = [files EXCEPT ![path] = bytes]
                  /\ doc' = Doc(path, bytes, bytes)
    /\ ui' = [ui EXCEPT !.step = "visible"]

\* A failed directory sync is still a visible publication.
Return(syncOK) ==
    /\ ui.step = "visible"
    /\ doc' = IF Bug = "revert" /\ ~syncOK /\ ui.op = "Rename"
              THEN [doc EXCEPT !.path = dst] ELSE doc
    /\ ui' = Idle
    /\ UNCHANGED files

Next ==
    \/ Edit \/ Cancel \/ Open \/ Compare \/ Publish
    \/ \E op \in Operations : Request(op)
    \/ \E p \in Names : Peer(p)
    \/ \E b \in BOOLEAN : Proceed(b) \/ Return(b)

TypeOK ==
    /\ files \in [Names -> Entries]
    /\ doc \in [path : Names, base : Images \cup {"absent"}, draft : Images]
    /\ ui = Idle \/ ui \in [step : {"review", "ready", "locked", "visible"},
                           op : Operations, confirmed : BOOLEAN]
Consent == ui.step \in {"ready", "locked"} /\ needsConsent => ui.confirmed
FollowsCommit == ui.step = "visible" => files[src] = doc.base

committing == ui.step = "locked" /\ ui'.step = "visible"
Fresh == [][committing /\ ui.op \in {"Save", "Delete", "Rename"} =>
    files[src] = doc.base]_vars
Exclusive == [][committing /\ ui.op \in {"New", "Copy", "Rename"} =>
    files[dst] = "absent"]_vars
Move == [][committing /\ ui.op = "Rename" =>
    /\ files'[src] = "absent" /\ files'[dst] = files[src]
    /\ doc'.path = dst /\ doc'.base = doc.base /\ doc'.draft = doc.draft]_vars
Remove == [][committing /\ ui.op = "Delete" =>
    /\ doc.base \in Images /\ ui.confirmed
    /\ files'[src] = "absent" /\ files'[dst] = files[dst]
    /\ doc'.base = "absent" /\ doc'.draft = "blank"]_vars
Rescue == [][committing /\ ui.op = "Copy" =>
    /\ files'[src] = files[src] /\ files'[dst] = doc.draft
    /\ doc'.path = dst /\ doc'.draft = doc.draft]_vars
Create == [][committing /\ ui.op = "New" =>
    /\ files'[src] = files[src] /\ files'[dst] = "blank"
    /\ doc'.path = dst /\ doc'.draft = "blank" /\ (~dirty \/ ui.confirmed)]_vars
Save == [][committing /\ ui.op = "Save" =>
    /\ files'[src] = doc.draft /\ files'[dst] = files[dst]
    /\ doc'.path = src /\ doc'.draft = doc.draft]_vars
\* Before publication, returning to idle either keeps the entire editor
\* or opens the requested valid workflow with consent to lose any edits.
KeepOnFailure == [][ui.step \in {"review", "ready", "locked"} /\ ui' = Idle =>
    /\ UNCHANGED files
    /\ \/ UNCHANGED doc
       \/ /\ ui.op = "Open" /\ ui.step = "ready" /\ (~dirty \/ ui.confirmed)
          /\ files[dst] \in Images /\ doc' = Doc(dst, files[dst], files[dst])]_vars
KeepOnWarning == [][ui.step = "visible" /\ ui' = Idle =>
    UNCHANGED <<files, doc>>]_vars
=========================================================================
