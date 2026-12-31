--------------------------- MODULE Feedback ---------------------------------
EXTENDS Naturals, Sequences, TLC
CONSTANT Bug
ASSUME Bug \in {"none", "auth", "unavailable", "reset", "omit", "reply",
                "launch", "machine", "early", "occupied", "stall", "partial",
                "accepted", "finished", "stopped", "unbounded", "forget", "retry"}

\* Two requests straddle a single admission. 1 duplicate, 2 conflict,
\* 3 busy, 4 receipts full, 5 unauthorized, 6 source unavailable.
Status == <<200,409,429,503,401,503>>
Zero == <<0,0,0,0>>
VARIABLES human, pc, requests, replies, worker, counts, shown, report, stream, sent, error
vars == <<human, pc, requests, replies, worker, counts, shown, report, stream, sent, error>>
Init ==
    /\ human \in BOOLEAN /\ pc = 0 /\ worker = 0 /\ error = FALSE
    /\ requests = <<>> /\ replies = <<>> /\ counts = Zero /\ shown = Zero /\ report = <<>>
    /\ stream = <<>> /\ sent = 0
Pending == sent < Len(stream)
Done == error \/ (pc = 5 /\ ~Pending)

\* A stream is the immutable transmitted prefix and the pending FIFO.
\* Each frame has two bytes, one payload and one line terminator.
\* A blocked first write (start=0) drops a notice before any output.
Packet(r) ==
    /\ pc \in {0, 2} /\ pc' = pc + 1
    /\ requests' = Append(requests, r)
    /\ replies' = Append(replies, IF Bug = "reply" /\ Pending THEN 500 ELSE Status[r])
    /\ worker' = IF Bug = "launch" THEN 1 ELSE worker
    /\ LET category == CASE r = 5 /\ Bug = "auth" -> 1
                         [] r = 6 /\ Bug = "unavailable" -> 4
                         [] OTHER -> r
           eligible == category <= 4
           base == IF Bug = "reset" THEN Zero ELSE counts
       IN /\ counts' = IF eligible /\ ~(Bug = "omit" /\ Pending)
                       THEN [base EXCEPT ![category] = @ + 1] ELSE base
          /\ report' = IF Bug = "early" THEN counts' ELSE report
    /\ UNCHANGED <<human, error, stream, sent, shown>>

\* The rate-limited next poll may retry a dropped notice or combine
\* multiple declines. A successful start acknowledges all current totals.
Advise(start) ==
    /\ pc < 5 /\ counts # shown /\ (human \/ Bug = "machine")
    /\ ~Pending \/ Bug = "occupied"
    /\ stream' = IF start = 1 \/ Bug = "stall" THEN stream \o <<7,8>> ELSE stream
    /\ sent' = sent + start
    /\ shown' = IF start = 1 \/ Bug = "forget" THEN counts ELSE shown
    /\ UNCHANGED <<human, error, pc, requests, replies, worker, counts, report>>

\* Reliable lifecycle frames append after the unsent suffix. Job outcome
\* is a supplied event. The feedback path cannot cause another admission.
Lifecycle ==
    /\ pc \in {1,3,4} /\ pc' = pc + 1
    /\ worker' = CASE pc = 1 -> 1 [] pc = 3 -> 2 [] OTHER -> worker
    /\ replies' = IF pc = 1 THEN Append(replies, 202) ELSE replies
    /\ report' = IF pc = 4 THEN counts ELSE report
    /\ LET frame == CASE pc = 1 -> <<1,2>> [] pc = 3 -> <<3,4>> [] OTHER -> <<5,6>>
           skip == CASE pc = 1 -> "accepted" [] pc = 3 -> "finished" [] OTHER -> "stopped"
           prior == IF Bug = "partial" /\ Pending /\ sent > 0 /\ stream[sent] = 7
                    THEN SubSeq(stream, 1, sent) ELSE stream
       IN stream' = IF Bug = skip THEN stream ELSE prior \o frame
    /\ UNCHANGED <<human, requests, counts, sent, error, shown>>
Flush ==
    /\ Pending /\ sent' = sent + 1
    /\ UNCHANGED <<human, pc, requests, replies, worker, counts, shown, report, stream, error>>
Expire ==
    /\ Pending /\ Bug # "unbounded" /\ error' = TRUE
    \* A fresh writer must never splice a diagnostic into a partial line.
    /\ LET retry == Bug = "retry" /\ sent > 0 /\ stream[sent] \in {1,3,5,7}
       IN /\ stream' = IF retry THEN Append(SubSeq(stream, 1, sent), 9) ELSE stream
          /\ sent' = IF retry THEN sent + 1 ELSE sent
    /\ UNCHANGED <<human, pc, requests, replies, worker, counts, shown, report>>

RECURSIVE Code(_)
Code(s) == IF s = <<>> THEN "" ELSE ToString(Head(s)) \o Code(Tail(s))
Key == (IF human THEN "H" ELSE "J") \o ToString(pc) \o Code(requests) \o "/"
    \o Code(replies) \o "/" \o ToString(worker) \o Code(counts) \o Code(shown) \o "/" \o Code(report)
    \o "/" \o Code(stream) \o "/" \o ToString(sent) \o (IF error THEN "!" ELSE "")
Emit(action) == IF Bug = "none" THEN PrintT(<<Key, action, Key'>>) ELSE TRUE
Drive ==
    \/ \E r \in 1..6 : Packet(r) /\ Emit("packet")
    \/ \E start \in 0..1 : Advise(start) /\ Emit("notice")
    \/ Lifecycle /\ Emit("job")
Progress == ~Done /\ (Drive \/ (Flush /\ Emit("flush")) \/ (Expire /\ Emit("deadline")))
Next == Progress \/ (Done /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
Settles == <>[]Done

N(i,j) == IF Len(requests) >= j /\ requests[j] = i THEN 1 ELSE 0
Totals == \A i \in 1..4 : counts[i] = N(i,1) + N(i,2)
Reported == report = (IF pc = 5 THEN counts ELSE <<>>)
Single == worker = (IF pc < 2 THEN 0 ELSE IF pc < 4 THEN 1 ELSE 2)
Replies == replies = CASE pc = 0 -> <<>> [] pc = 1 -> <<Status[requests[1]]>>
                       [] pc = 2 -> <<Status[requests[1]],202>>
                       [] OTHER -> <<Status[requests[1]],202,Status[requests[2]]>>
Notice == [][pc' = pc /\ (stream' # stream \/ shown' # shown) =>
            human /\ ~Pending /\ counts # shown /\ shown' = counts
            /\ sent' > sent /\ stream' = stream \o <<7,8>>]_vars
Reliable == [][pc' # pc /\ pc \in {1,3,4} =>
              stream' = Append(Append(stream, IF pc = 4 THEN 5 ELSE pc),
                               IF pc = 4 THEN 6 ELSE pc + 1) /\ sent' = sent]_vars
Timeout == ~Done /\ Pending => ENABLED Expire
Silent == [][~error /\ error' => UNCHANGED <<stream, sent>>]_vars
=============================================================================
