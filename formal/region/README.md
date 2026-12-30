# Which nodes repeat

[Region.tla](Region.tla) checks the compiler's choice of nodes before a
counted loop runs. Use `./formal/region/check` or add `--traces` to see
both deliberately broken choices.

The input is a forward DAG. Number nodes in a topological order. Choose
any subset of forward edges, and any Start and End in that order, including
the same node. Compute ancestors of End in reverse order, then walk forward
from Start inside those ancestors. Reject an unreachable End. Reject a
wire from the body to the outside unless it leaves End. An input from
outside the body can feed any member and keeps its original source.

The reference definition independently enumerates all simple paths from
Start to End. A subset of vertices defines a path when consecutive vertices
in the topological order share an edge. Their union must equal the computed
body. Every accepted region must be safe to expand at End's position. All
external prerequisites precede End, and all external consumers follow it.
Weak fairness of the finite scan implies termination.

TLC 2.19 checked 168,960 distinct states for five vertices, covering 1,024
edge sets and 15 endpoint pairs. The four-vertex controls show why both
passes and the exit check matter. Spill includes a side branch that cannot
reach End. Bypass allows an intermediate value to escape.

This model covers one region. Cycles, reversed endpoints, overlapping
regions, types, package expansion and resource limits are compiler checks.
The [execution model](../repeat/README.md) starts after region validation.
