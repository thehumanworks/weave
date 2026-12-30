--------------------------- MODULE Region ---------------------------
EXTENDS Naturals, FiniteSets

\* Every DAG can be numbered in topological order. Choose its edges
\* independently of both endpoints. A single node is a valid region.
CONSTANTS N, Mutation
Nodes == 1..N
Forward == {e \in Nodes \X Nodes : e[1] < e[2]}
VARIABLES edges, start, finish, cursor, ancestors, members
vars == <<edges, start, finish, cursor, ancestors, members>>

Init ==
    /\ edges \in SUBSET Forward
    /\ start \in Nodes
    /\ finish \in start..N
    /\ cursor = 1
    /\ ancestors = {finish}
    /\ members = {start}

\* First collect predecessors in reverse order, then grow the body
\* forward from start, restricted to predecessors of finish.
Scan ==
    /\ cursor <= 2*N
    /\ cursor' = cursor + 1
    /\ UNCHANGED <<edges, start, finish>>
    /\ IF cursor <= N
       THEN LET v == N + 1 - cursor IN
            /\ ancestors' = IF v \in ancestors
                 THEN ancestors \cup {u \in Nodes : <<u,v>> \in edges}
                 ELSE ancestors
            /\ UNCHANGED members
       ELSE LET v == cursor - N IN
            /\ members' = IF (v \in ancestors \/ Mutation = "spill")
                            /\ (\E u \in members : <<u,v>> \in edges)
                          THEN members \cup {v} ELSE members
            /\ UNCHANGED ancestors
Done == cursor > 2*N
Next == Scan \/ (Done /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Scan)

\* Independent reference: enumerate simple paths by their vertex sets.
\* The topological numbering fixes the order within each such set.
Path(p) ==
    /\ {start,finish} \subseteq p
    /\ \A u,v \in p :
         (u < v /\ ~ (\E w \in p : u < w /\ w < v)) => <<u,v>> \in edges
Paths == {p \in SUBSET (start..finish) : Path(p)}
Expected == UNION Paths
Closed(body) ==
    \A e \in edges : (e[1] \in body /\ e[1] # finish) => e[2] \in body
Accepted == start \in ancestors /\ (Mutation = "bypass" \/ Closed(members))
ExactBody == Done /\ start \in ancestors => members = Expected
ExactBoundary == Done => (Accepted <=> (Paths # {} /\ Closed(Expected)))
\* All external prerequisites already exist when the body is emitted at
\* finish. No outside consumer could need an earlier occurrence.
CanExpand ==
    Done /\ Accepted =>
      \A e \in edges :
          /\ (e[1] \notin members /\ e[2] \in members) => e[1] < finish
          /\ (e[1] \in members /\ e[2] \notin members) => e[2] > finish
Progress == <>Done
=====================================================================
