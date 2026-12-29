------------------------------ MODULE Retry ------------------------------
EXTENDS Naturals, FiniteSets, Sequences, TLC

CONSTANTS Fault, Export
ASSUME Fault \in {"none", "pending", "stale", "all"} /\ Export \in BOOLEAN

\* One immutable plan. Keep the original scheduler and its provenance model.
VARIABLES run, phase, last, starts, inputs, retries, request, archive
D == INSTANCE Diamond WITH Bug <- "none", Export <- FALSE
history == <<retries, request, archive>>
vars == <<run, phase, last, starts, inputs, history>>
Init ==
    /\ D!Init
    /\ retries = 0
    /\ request = "-"
    /\ archive = last

Launch == D!Launch /\ UNCHANGED history
Complete == D!Return /\ UNCHANGED history
Log(action, name) ==
    IF Export THEN PrintT(<<D!Code(phase), action, name, D!Code(phase')>>)
              ELSE TRUE

Fresh ==
    /\ D!Reset
    /\ retries' = 0
    /\ request' = "-"
    /\ archive' = last
    /\ Log("fresh", "-")

Failures == {n \in D!Nodes : phase[n] = "F"}
Reopen(roots) ==
    roots \cup {n \in D!Nodes : phase[n] = "B" /\
                                \E p \in roots : D!Downstream(p, n)}
RetryPhase(roots) ==
    [n \in D!Nodes |->
        IF n \notin Reopen(roots) THEN phase[n]
        ELSE IF Fault # "pending" /\ \E p \in Failures \ roots : D!Downstream(p, n)
             THEN "B" ELSE "P"]

\* Negative control. Restore a successful sibling by name from an old run.
Restore(roots) ==
    IF Fault = "stale" /\ roots = {"claude"} /\ phase.codex = "S"
       /\ archive.codex = <<"codex", 1>>
    THEN [last EXCEPT !.codex = archive.codex] ELSE last

Retry(name) ==
    LET roots == IF name = "-" \/ Fault = "all" THEN Failures ELSE {name}
    IN  /\ D!Terminal /\ retries < 2 /\ Failures # {}
        /\ retries' = retries + 1
        /\ request' = name
        /\ phase' = RetryPhase(roots)
        /\ starts' = [n \in D!Nodes |-> IF n \in roots THEN 0 ELSE starts[n]]
        /\ inputs' = [n \in D!Nodes |->
                          IF n \in roots THEN D!EmptyInputs[n] ELSE inputs[n]]
        /\ last' = Restore(roots)
        /\ UNCHANGED <<run, archive>>
        /\ Log("retry", name)

Next == Launch \/ Complete \/ Fresh
        \/ (\E name \in Failures \cup {"-"} : Retry(name))
        \/ (D!Terminal /\ UNCHANGED vars)

Safety ==
    /\ D!TypeOK /\ retries \in 0..2 /\ request \in D!Nodes \cup {"-"}
    /\ Cardinality({n \in D!Nodes : phase[n] = "R"}) <= 2
    /\ D!Once /\ D!Publication /\ D!FreshInputs /\ D!EagerBlocking

\* Use local parent states to check a retry independently of Reopen's closure.
\* D!EagerBlocking determines which formerly blocked nodes must stay blocked.
Transitions ==
    /\ run' # run =>
        (D!Terminal /\ run' = run + 1 /\ phase' = D!Pending
         /\ starts' = D!Zeros /\ inputs' = D!EmptyInputs)
    /\ run' = run =>
        (\A n \in D!Nodes : phase[n] = "S" =>
            UNCHANGED <<phase[n], last[n], inputs[n], starts[n]>>)
    /\ run' = run /\ retries' # retries =>
        /\ D!Terminal /\ retries' = retries + 1
        /\ Failures # {} /\ request' \in Failures \cup {"-"}
        /\ \A n \in D!Nodes :
            /\ (n \in Failures => phase'[n] = IF request' \in {n, "-"} THEN "P" ELSE "F")
            /\ (phase[n] = "B" => phase'[n] \in {"P", "B"})
    /\ run' = run /\ retries' = retries =>
        (\A n \in D!Nodes : phase[n] \in {"F", "B"} => phase'[n] = phase[n])

Spec == Init /\ [][Next]_vars /\ WF_vars(Launch) /\ WF_vars(Complete)
ValidChanges == [][Transitions]_vars
Quiesces == <>[]D!Terminal
FreshInputs == D!FreshInputs
=============================================================================
