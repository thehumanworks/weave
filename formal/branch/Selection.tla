---------------------------- MODULE Selection ----------------------------
EXTENDS Naturals, FiniteSets, Sequences, TLC

\* Index order is declaration order. A unit is half a probability.
\* Mode 0 means all qualifiers. Port 4 is the optional fallback.
CONSTANT Fault
Ports == 1..3
Names == <<"z", "a", "m">>
Scores == [Ports -> 0..2]
VARIABLES rule, selected

Eligible == {i \in Ports : rule.score[i] >= rule.threshold[i]}
Ahead(i, j) ==
    rule.score[i] > rule.score[j] \/
    (rule.score[i] = rule.score[j] /\ IF Fault = "tie" THEN i > j ELSE i < j)
Pick ==
    LET pool == IF Fault = "filter" THEN Ports ELSE Eligible
    IN IF rule.mode = 0 THEN Eligible
       ELSE {j \in Eligible : Cardinality({i \in pool : Ahead(i, j)}) < rule.mode}

\* Check the result as a set. No missing qualifiers unless capacity is
\* full. Every winner must outrank every eligible omission.
Correct ==
    IF rule.kind = "if" THEN
        /\ selected \in {{"true"}, {"false"}}
        /\ ("true" \in selected) = rule.condition
    ELSE IF Eligible = {} THEN selected = (IF rule.fallback THEN {4} ELSE {})
    ELSE /\ selected \subseteq Eligible
         /\ IF rule.mode = 0 THEN selected = Eligible
            ELSE /\ Cardinality(selected) <= rule.mode
                 /\ selected # Eligible => Cardinality(selected) = rule.mode
         /\ \A i \in selected : \A j \in Eligible \ selected :
             rule.score[i] > rule.score[j] \/ (rule.score[i] = rule.score[j] /\ i < j)

RECURSIVE Labels(_)
Labels(s) ==
    IF s = {} THEN "-"
    ELSE LET i == CHOOSE n \in s : \A m \in s : n <= m
         IN IF s = {i} THEN Names[i] ELSE Names[i] \o "," \o Labels(s \ {i})
Export ==
    IF Fault = "none" /\ rule.mode # 3 /\ ~rule.fallback /\
       rule.threshold \in {<<1,1,1>>, <<2,0,1>>}
    THEN PrintT(<<IF rule.mode = 0 THEN "all" ELSE ToString(rule.mode),
                  rule.score[1], rule.score[2], rule.score[3],
                  rule.threshold[1], rule.threshold[2], rule.threshold[3], Labels(selected)>>)
    ELSE TRUE

Decision ==
    /\ rule \in [kind : {"decision"}, score : Scores, threshold : Scores,
                 mode : 0..3, fallback : BOOLEAN]
    /\ selected = IF Pick = {} /\ rule.fallback THEN {4} ELSE Pick
    /\ Export
If ==
    /\ rule \in [kind : {"if"}, condition : BOOLEAN]
    /\ selected = IF rule.condition THEN {"true"} ELSE {"false"}
Init == Decision \/ If
Next == UNCHANGED <<rule, selected>>
=============================================================================
