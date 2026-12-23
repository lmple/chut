---- MODULE Probe ----
\* Not a model of chut. check.sh runs it to show that this TLC reports a pass, a
\* violated invariant and a violated temporal property the way check.sh expects.
EXTENDS Naturals

VARIABLE x

Init == x = 0
Next == x < 3 /\ x' = x + 1

Spec == Init /\ [][Next]_x /\ WF_x(Next)
Unfair == Init /\ [][Next]_x

TypeOK == x \in 0..3
Small == x < 2
Done == <>(x = 3)
====
