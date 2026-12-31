# Creating an absent workflow

Ask a default server in an empty directory to propose a new workflow. Nothing
appears on disk at the destination until an operator grants the exact proposal
and a client applies it. A server in that directory pinned to the proposed name
can also apply it. A server pinned to a sibling, or in another directory,
cannot spend the grant.

* If a person saves first, their bytes survive, including when they create
  the file while Weave is syncing the temporary file.
* Lose the reply to a successful save. Remove the saved file and deliver
  the same request again. The name must stay absent.
* A proposal for `new.weave` can be applied through the exact
  `--file new.weave` pin. An unpinned server accepts only selected JSON
  names, so it refuses that same ticket.

## Bounds and checks

Run `nix develop -c ./formal/mcp/check --traces` from the repository root.
[Create.tla](Create.tla) starts after preview with one pending or locally
approved ticket. Two deliveries can overlap or follow a lost reply. The
first uses one of six server and name combinations. The second uses an
exact pin. One independent creation and one removal may occur in either
order. As with [ordinary saves](../../save/), returning to the original
base is allowed. Here that base is absence.

TLC 2.19 explored 753 distinct states to depth 9. The [Python
oracle](creation.py) derives spent status from the two call histories,
checks concrete directory, filename and pin combinations, and tracks
an optional byte string at the destination. All 1,569 labelled non-idle
transitions agree with TLC.

`Review` checks the [server scope](../../../src/mcp.rs) and absence.
`Claim` spends the [one-use grant](../../../src/approval.rs). Occupation
between these steps can waste a grant. The [document writer](../../../src/document.rs)
checks again under lock at `Stage`. The final `Publish` uses atomic creation
without replacement. `Stop` permits failure after consumption and before
publication. A lost reply also covers uncertain durability after publication.

| Broken variant | Required counterexample |
|---|---|
| `sibling`, `elsewhere`, `excluded` | An unrelated pin, a different workspace or a directory server with a restricted name claims the grant. |
| `automatic` | A client spends a pending ticket without operator approval. |
| `skipCheck` | A caller passes review despite a new occupant. |
| `replace` | A writer creates the file after staging. Publication overwrites it. |
| `restoreGrant` | Losing the reply restores the spent ticket. Removing the destination permits a second publication. |

Weak fairness of `Progress` requires enabled calls eventually to advance.
Each has finitely many steps and can settle by refusal. No successful save
or delivery is promised. The model assumes one stable workspace identity,
an exact immutable proposal, an atomic grant store and filesystem support
for exclusive publication. It abstracts pathname resolution, aliasing, byte
encoding, expiry and machine crashes. These require separate tests.
