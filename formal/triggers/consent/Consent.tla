---------------------------- MODULE Consent -----------------------------------
EXTENDS Sequences, TLC

CONSTANT Fault
Selection == {"bytes","source","cwd","workspace","state","trigger","bounds"}
Terminal == {"detached","background","raw","expired"}
Mutable == Selection \cup (Terminal \ {"expired"}) \cup {"journal"}
Bad == {"eof","blank","wrong","short","extra","pipe","old"}
Checkpoints == {"answered","token","bound","pinned"}
ASSUME Fault \in {"none","stop","early","reuse","restore","generation","substitute"}
    \cup Selection \cup Terminal \cup Bad \cup {"journal"} \cup Checkpoints

VARIABLES kind, session, phase, grant, drift, stop, used
vars == <<kind,session,phase,grant,drift,stop,used>>
Init ==
    /\ kind \in {"schedule","webhook"} /\ session = "first"
    /\ phase = "review" /\ grant = "-" /\ drift = "same"
    /\ stop = FALSE /\ used = "-"

Done == phase \in {"refused","ready"}
Original == drift \in {"same","restored"}
Present == ~stop /\ drift \notin Terminal
Valid == Present /\ Original

\* One departure from the frozen selection, possibly followed by a
\* byte-identical restore. A signal and expiry cannot be undone.
Change(field) ==
    /\ ~Done /\ drift = "same" /\ drift' = field
    /\ (field = "journal" => phase = "pinned")
    /\ UNCHANGED <<kind,session,phase,grant,stop,used>>
Restore ==
    /\ drift \in Mutable /\ drift' = "restored"
    /\ phase' = IF Fault = "restore" /\ phase = "refused" /\ grant = session
                   /\ drift = "bytes" THEN "review" ELSE phase
    /\ UNCHANGED <<kind,session,grant,stop,used>>
Interrupt ==
    /\ ~Done /\ ~stop /\ stop' = TRUE
    /\ UNCHANGED <<kind,session,phase,grant,drift,used>>

\* No terminal input is taken from stdin. The pipe case supplies the
\* right line on the wrong stream. Old is the first session's response.
CanTalk == (~stop \/ Fault = "stop") /\ (drift \notin Terminal \/ Fault = drift)
Prompt ==
    /\ phase = "review"
    /\ phase' = IF ~CanTalk THEN "refused"
                ELSE IF Fault = "early" THEN "answered" ELSE "prompt"
    /\ UNCHANGED <<kind,session,grant,drift,stop,used>>
Answer(line) ==
    /\ phase = "prompt" /\ (line = "old" => session = "second")
    /\ LET allow == CanTalk /\ (line = "exact" \/ line = Fault)
       IN /\ phase' = IF allow THEN "answered" ELSE "refused"
          /\ grant' = IF ~allow THEN "-" ELSE IF line = "exact" THEN session ELSE line
    /\ UNCHANGED <<kind,session,drift,stop,used>>

\* No callback can change options in the Rust invocation. Include a
\* hypothetical substitution to make their binding observable here.
NextGate == CASE phase = "answered" -> IF kind = "webhook" THEN "bearer" ELSE "pin"
            [] phase = "token"      -> "bind"
            [] phase = "bound"      -> "pin"
            [] phase = "pinned"     -> "ready"
Check ==
    /\ phase \in Checkpoints
    /\ LET ok == CanTalk /\ (Original \/ drift = Fault)
                         /\ ~(drift = "restored" /\ Fault = "generation")
           skip == phase = Fault /\ (phase # "answered" \/ kind = "webhook")
       IN phase' = IF ok \/ skip THEN NextGate ELSE "refused"
    /\ UNCHANGED <<kind,session,grant,drift,stop,used>>

\* An effect can be overtaken after its last check. Failure and cancellation
\* cannot undo a completed read, a local bind or an opened journal.
Effect(outcome) ==
    /\ phase \in {"bearer","bind","pin"}
    /\ phase' = CASE outcome = "fail" -> "refused"
                [] phase = "bearer" -> "token"
                [] phase = "bind" -> "bound"
                [] OTHER -> "pinned"
    /\ used' = IF phase = "bearer" THEN used
               ELSE IF Fault = "substitute" /\ drift \in Selection THEN drift ELSE "reviewed"
    /\ UNCHANGED <<kind,session,grant,drift,stop>>

\* Stop the successful session. The next invocation starts from a new
\* successful preflight of the same selection with a fresh challenge.
Restart ==
    /\ phase = "ready" /\ session = "first" /\ session' = "second"
    /\ phase' = IF Fault = "reuse" THEN "answered" ELSE "review"
    /\ grant' = IF Fault = "reuse" THEN grant ELSE "-"
    /\ drift' = "same" /\ stop' = FALSE /\ used' = "-" /\ kind' = kind

Key == kind \o "/" \o session \o "/" \o phase \o "/" \o grant \o "/" \o drift
       \o (IF stop THEN "-" ELSE "+") \o used
Emit(label) == IF Fault = "none" THEN PrintT(<<Key,label,Key'>>) ELSE TRUE
Progress ==
    \/ Prompt /\ Emit("show")
    \/ \E line \in Bad \cup {"exact"} : Answer(line) /\ Emit("answer-" \o line)
    \/ Check /\ Emit("check")
    \/ \E result \in {"ok","fail"} : Effect(result) /\ Emit(phase \o "-" \o result)
Next ==
    \/ Progress
    \/ \E field \in Mutable \cup {"expired"} : Change(field) /\ Emit("change-" \o field)
    \/ Restore /\ Emit("restore")
    \/ Interrupt /\ Emit("stop")
    \/ Restart /\ Emit("again")
    \/ Done /\ UNCHANGED vars
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[]Done

OwnSession == phase \notin {"review","prompt","refused"} => grant = session
Frozen == used \in {"-","reviewed"}
SafeTerminal == [][((phase = "review" /\ phase' = "prompt")
                     \/ (phase = "prompt" /\ phase' = "answered")) => Present]_vars
Current == [][(phase \in Checkpoints /\ phase' \in {"bearer","bind","pin","ready"})
               => Valid]_vars
Exact == [][(phase \in Checkpoints /\ Valid) => phase' # "refused"]_vars
Closed == [][phase = "refused" => phase' = "refused"]_vars
\* Deliberately false. No process-local comparison locks a human editor.
NoLateEdit == [][phase = "bind" /\ phase' = "bound" => drift # "bytes"]_vars
=============================================================================
