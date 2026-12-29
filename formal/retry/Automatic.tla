---------------------------- MODULE Automatic ----------------------------
EXTENDS Naturals, FiniteSets

CONSTANT Defect
ASSUME Defect \in {"none", "origin", "cancel"}

\* One run, up to two retries. Keep the same scheduler and selection rules.
VARIABLES run, phase, last, starts, inputs, retries, request, archive
R == INSTANCE Retry WITH Fault <- "none", Export <- FALSE
VARIABLES optedIn, hooks, inherited, sawFailure, cancelled, stop, frozen
policy == <<optedIn, hooks>>
audit == <<inherited, sawFailure, cancelled, stop, frozen>>
scheduler == <<run, phase, last, starts, inputs, retries, request, archive>>
vars == <<scheduler, policy, audit>>
Terminal == R!D!Terminal
Failed == R!Failures
HasHook == \E n \in hooks : phase[n] = "S"

Init ==
    /\ R!Init
    /\ optedIn \in BOOLEAN /\ hooks \in SUBSET R!D!Nodes
    /\ inherited = {} /\ sawFailure = FALSE
    /\ cancelled = {} /\ stop = FALSE /\ frozen = FALSE

\* A failure observed earlier in this invocation still counts when a
\* successful sibling finishes last. Decide in the final outcome commit.
Finish ==
    /\ R!Complete
    /\ UNCHANGED <<inherited, policy>>
    /\ IF Terminal' THEN stop' \in BOOLEAN ELSE stop' = FALSE
    /\ LET new == Failed' \ Failed
       IN  /\ cancelled' = IF stop' THEN cancelled \cup new ELSE cancelled
           /\ sawFailure' = (sawFailure \/ (new # {} /\ ~stop'))
    /\ frozen' = (Terminal' /\ Failed' # {} /\ ~stop'
                  /\ optedIn /\ HasHook' /\ (Defect = "origin" \/ sawFailure')
                  /\ (Defect # "cancel" \/ cancelled' = {}))

\* Every scheduler invocation starts with a clean failure flag.
Begin ==
    /\ inherited' = Failed' /\ sawFailure' = FALSE
    /\ cancelled' = cancelled \cap Failed' /\ stop' = FALSE
    /\ UNCHANGED <<policy, frozen>>

RetryCommand ==
    /\ \E name \in Failed \cup {"-"} : R!Retry(name)
    /\ Begin

\* Fold a crash and reconciliation into one boundary. A resolved attempt
\* can finish the run or leave pending work for a new scheduler owner.
Recover ==
    /\ ~Terminal
    /\ (R!Complete \/ (sawFailure /\ UNCHANGED scheduler))
    /\ \A n \in R!D!Nodes : phase'[n] # "R"
    /\ Begin

Uninterrupted ==
    \/ /\ ~frozen
       /\ \/ R!Launch /\ UNCHANGED <<policy, audit>>
          \/ Finish
          \/ RetryCommand
    \/ Terminal /\ UNCHANGED vars
Next == Uninterrupted \/ (~frozen /\ Recover)

\* Compare final failures to the invocation's starting set independently
\* of the scheduler's sawFailure flag.
CorrectDecision ==
    /\ cancelled \subseteq Failed /\ inherited \subseteq Failed
    /\ sawFailure = ((Failed \ inherited) \ cancelled # {})
    /\ frozen = (Terminal /\ optedIn /\ HasHook /\ ~stop
                 /\ (Failed \ inherited) \ cancelled # {})
Permanent == [][frozen => UNCHANGED vars]_vars
=============================================================================
