--------------------------- MODULE PackageEnd ---------------------------
EXTENDS Barrier

\* Refine the closing card to a package with a side-effecting first step.
\* Waiting at its output alone cannot undo a premature setup.
CONSTANT GuardEntry
VARIABLE setup
allVars == <<vars, setup>>
Begin == Init /\ setup = {}
Setup(r) ==
    /\ r \in joined /\ r \notin setup /\ closed[r] = "open"
    /\ GuardEntry => work[r] = "ok"
    /\ setup' = setup \cup {r}
    /\ UNCHANGED vars
Move ==
    \E r \in Rounds :
        \/ Setup(r)
        \/ /\ UNCHANGED setup
           /\ \/ Start(r) \/ Finish(r) \/ Join(r)
              \/ /\ r \in setup \/ work[r] \in {"limited","failed"}
                 /\ Close(r)
PackageNext == Move \/ (Done /\ UNCHANGED allVars)
PackageSpec == Begin /\ [][PackageNext]_allVars /\ WF_allVars(Move)
EntryAfterSuccess == \A r \in setup : work[r] = "ok"
=========================================================================
