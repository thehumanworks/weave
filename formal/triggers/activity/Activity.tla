--------------------------- MODULE Activity ---------------------------------
EXTENDS Naturals, Sequences, TLC
CONSTANT Bug
ASSUME Bug \in {"none", "cwd", "source", "identity", "manual", "receipt",
                "slice", "route", "rollback", "lock", "blind", "split",
                "armed", "write", "prefix", "position", "gone", "revision",
                "evict", "stored", "workspace", "abandoned"}

\* Run IDs in creation order. 1 is an old inbox job, 2 a settled daily
\* replay, 3 a new daily job. They share a prefix. The static rows differ
\* from this scope by one field each, or have no trigger origin.
VARIABLES db, phase, recent, blocker, armed, choice, opened, scope
panel == <<phase, recent, blocker, armed, choice, opened, scope>>
vars == <<db, panel>>
Empty == <<0, "-">>
Init == /\ db = <<"f2", "s2", "-">> /\ phase = "request"
        /\ recent = Empty /\ blocker = Empty /\ armed = "?"
        /\ choice = 0 /\ opened = Empty /\ scope = "same"

\* Letters represent status. Digits are the observed revision. Losing a
\* forward or rollback owner adds one without changing the SQL header.
Live == {"r2", "r4", "r6", "b4"}
Orphan == {"i3", "i5", "i7", "k5"}
Stored == {"i8", "k8"}
Held == Live \cup Orphan \cup Stored
Raw(s) == CASE s = "i3" -> "r2" [] s = "i5" -> "r4" [] s = "i7" -> "r6"
            [] s = "k5" -> "b4" [] OTHER -> s
Value(i) == IF i = 0 THEN "-" ELSE IF i <= 3 THEN db[i] ELSE "r2"
Header(i) == <<i, Raw(Value(i))>>
Newest(ids) == IF ids = {} THEN 0 ELSE CHOOSE i \in ids : \A j \in ids : i >= j
Local == {i \in 1..3 : Value(i) \notin {"-", "x"}}
Busy == {i \in Local : Value(i) \in Held}

\* Writer operations are independent of the read. An older job can
\* re-enter after a newer one has settled. Only one may hold this scope.
Outcomes(s) ==
    CASE s = "f2" -> IF Busy = {} THEN {"x", "r4", "b4"} ELSE {"x"}
      [] s = "-" -> IF Busy = {} THEN {"r2"} ELSE {}
      [] s = "r2" -> {"i3", "s4"}
      [] s = "r4" -> {"r6", "i5", "s8"}
      [] s = "r6" -> {"i7", "s8"}
      [] s = "b4" -> {"k5", "u8"}
      [] s \in {"i5", "i7"} -> {"i8"}
      [] s = "k5" -> {"k8"}
      [] s \in {"s2", "s4", "s8", "u8"} -> {"x"}
      [] OTHER -> {}
Write(i) ==
    /\ \E s \in Outcomes(db[i]) : db' = [db EXCEPT ![i] = s]
    /\ UNCHANGED panel

\* One read transaction. The limit applies to recent history only.
Scan ==
    /\ phase = "request" /\ phase' = "scan"
    /\ LET excluded == <<"source", "cwd", "identity", "manual">>
           rows == (Local \ (IF Bug = "receipt" THEN {2} ELSE {}))
                   \cup {i \in 4..7 : Bug = excluded[i-3]}
           visible == {i \in rows : Value(i) \in Held
                       /\ (Bug # "slice" \/ i = Newest(rows))
                       /\ (Bug # "route" \/ i # 1)
                       /\ (Bug # "stored" \/ Value(i) \notin Stored)
                       /\ (Bug # "rollback" \/ Value(i) \notin {"b4", "k5"})}
       IN /\ recent' = Header(Newest(rows))
          /\ blocker' = Header(Newest(visible))
    /\ UNCHANGED <<db, armed, choice, opened, scope>>

\* An obtainable lock requires a new read of the committed revision.
\* If it changed, fail closed. Never mix two versions of the same run.
id == blocker[1]
lost == blocker[2] \in Live /\ Value(id) \notin Live
drift == lost /\ Header(id) # blocker
Projected == IF lost THEN <<id, Value(id)>> ELSE blocker
Publish ==
    /\ phase = "scan"
    /\ phase' = IF drift /\ Bug # "blind" THEN "refresh" ELSE "view"
    /\ blocker' = IF Bug = "lock" \/ drift THEN blocker ELSE Projected
    /\ recent' = IF Bug # "split" /\ recent = blocker THEN blocker' ELSE recent
    /\ armed' = IF Bug = "armed" /\ id # 0 THEN "yes" ELSE "?"
    /\ db' = IF Bug = "write" THEN [db EXCEPT ![2] = "x"] ELSE db
    /\ UNCHANGED <<choice, opened, scope>>

\* A tap carries one displayed run, independent of subsequent insertions.
Load(row, workspace) ==
    /\ phase = "view" /\ row # Empty
    /\ choice' = row[1] /\ scope' = workspace
    /\ LET target == CASE Bug = "position" /\ row = recent -> Newest(Local)
                        [] Bug = "prefix" -> 1
                        [] OTHER -> row[1]
           now == <<target, Value(target)>>
           ok == target \in Local /\ (workspace = "same" \/ Bug = "workspace")
                 /\ (Bug # "evict" \/ row # recent \/ target = Newest(Local))
                 /\ (row = now \/ target # row[1]
                 \/ (Bug = "abandoned" /\ row = Header(target))
                 \/ (Bug = "revision" /\ Value(target) = "r6" /\ row[2] = "r4"))
           gone == Bug = "gone" /\ target \notin Local
       IN /\ phase' = IF ok \/ gone THEN "opened" ELSE "refresh"
          /\ opened' = IF gone THEN row ELSE IF ok THEN now ELSE Empty
    /\ UNCHANGED <<db, recent, blocker, armed>>

Code(row) == ToString(row[1]) \o row[2]
Key == db[1] \o db[2] \o db[3] \o "/" \o phase \o "/" \o Code(recent)
       \o "/" \o Code(blocker) \o "/" \o armed \o "/" \o ToString(choice) \o Code(opened)
       \o "/" \o scope
Emit(action) == IF Bug = "none" THEN PrintT(<<Key, action, Key'>>) ELSE TRUE
Reader ==
    \/ Scan /\ Emit("scan")
    \/ Publish /\ Emit("publish")
    \/ \E row \in {recent, blocker}, workspace \in {"same", "moved"} :
        Load(row, workspace) /\ Emit("open")
Done == phase \in {"opened", "refresh"} \/ (phase = "view" /\ recent = Empty)
Next == \/ Reader
        \/ ~Done /\ \E i \in 1..3 : Write(i) /\ Emit("write")
        \/ Done /\ UNCHANGED vars
Spec == Init /\ [][Next]_vars /\ WF_vars(Reader)
Settles == <>[]Done

Scoped == [][phase' = "scan" /\ phase = "request" => recent' = Header(Newest(Local))]_vars
Occupied == [][phase' = "scan" /\ phase = "request" => blocker' = Header(Newest(Busy))]_vars
Owner == [][phase = "scan" /\ phase' # phase =>
            IF drift THEN phase' = "refresh" ELSE phase' = "view" /\ blocker' = Projected
            /\ recent' = (IF recent = blocker THEN Projected ELSE recent)]_vars
Inert == [][phase' # phase => UNCHANGED db]_vars
Unknown == armed = "?"
Selected == phase = "opened" =>
            /\ opened[1] = choice /\ opened \in {recent, blocker}
            /\ scope = "same" /\ choice \in Local /\ opened[2] = Value(choice)
Available == [][phase = "view" /\ scope' = "same" /\ choice' \in Local
                /\ <<choice', Value(choice')>> \in {recent, blocker} => phase' = "opened"]_vars

\* Deliberately false. A finished owner can leave a stale view on screen.
AlwaysFresh == phase = "view" /\ id # 0 => Value(id) \in Held
=============================================================================
