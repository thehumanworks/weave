# Editing a trigger while listening

## Acceptance and failure cases

Start a foreground listener for a saved trigger. Separately approve an MCP
edit that changes its event input under the same trigger ID. Pause a
delivery while it waits for the SQLite writer.

* If the edit publishes before the final file observation, the listener
  refuses the changed bytes. Restoring the base after observing a mismatch
  cannot restart it. An edit and exact restore between observations are
  indistinguishable from unchanged bytes.
* If the change follows that observation, the pending run and dispatched
  task must still use the original approved event binding. Editing alone
  must never arm another binding or start work.
* Save a spacing change after MCP review and before publication. The writer
  must preserve the human version. Restore the base after that conflict or
  after a successful apply with a lost reply. Redelivery must not republish
  a spent edit.
* If the spacing change is already visible at the first MCP recheck, the
  grant is unspent. An explicit retry with the exact base restored and
  approval still valid can proceed.

Run `nix develop -c ./formal/triggers/coauthor/check` from the root. Append
`--traces` to inspect the witnesses. No fixture needs updating.

## What is atomic

* `Recheck` and `Retry` represent preview reconstruction in
  [MCP apply](../../../src/mcp/edit.rs). `Spend` consumes the ticket before
  the save attempt. `Publish` combines the exact original-byte comparison
  and rename in [document replacement](../../../src/document.rs). This
  assumes cooperating writers take the same directory lock. The MCP writer
  uses a nonblocking lock. We model an acquired lock and a human save
  winning before acquisition. A busy lock also spends the grant.
* `Offer` and `Observe` are the two [source checks](../../../src/trigger/source.rs)
  in [the listener](../../../src/listen.rs). Between them the journal writer
  can be busy. The [admission transaction](../../../src/recovery/delivery.rs)
  derives a run from the reviewed workflow and checks for a changed
  selection before `Commit`. `Launch` passes that immutable pending run to
  [the worker](../../../src/listen/runner.rs). The snapshot label denotes the
  original event **binding**. The actual run also contains an event envelope.

The document lock and SQLite transaction are independent. The check requires
TLC to disprove `NoOvertake` on the correct model. One witness goes through
`Spend → Offer → Observe → Publish → Commit`. The pending record can become
visible **after** an edit and still use the original binding. The decisive
file observation is the final source read. A subsequent rename cannot
revoke earlier work.

## Bounds and controls

One operator-approved edit, up to one retry of a stale preview, one
duplicate after a lost reply or failed comparison, one foreground listener
with one eligible delivery, one optional formatting save and one optional
exact undo. The grant stays valid until spent. The session has capacity,
the event is fresh, and no cancellation, crash or I/O error intervenes.
Weak fairness of `Progress` assumes the participating attempts and their
replies or failures eventually complete, including release of the journal
writer. Finite actor histories then settle in a terminal pair of outcomes.
This says nothing about completion or uniqueness of external effects.

The [independent oracle](oracle.py) enumerates ordered outcome histories
over three concrete trigger byte strings, filters interleavings by the
bytes observed, and reconstructs model states from those histories.
It agrees with TLC on 195 states and 384 labelled non-stuttering edges.
The script also requires the predicted violation for each mutation.

| Mutation | Required witness |
| --- | --- |
| `writer` | Overwrites a concurrent spacing change |
| `premature`, `unchecked` | Refuses restored preclaim bytes, or publishes without spending |
| `lost`, `conflict` | Publishes again after a spent attempt and exact undo |
| `activate` | Edit alone starts work |
| `binding`, `spacing` | Accepts changed input or changed formatting after waiting |
| `generation`, `rearm` | Rejects an unobserved edit and undo, or clears an observed stop |
| `snapshot`, `launch` | Uses a later file at SQL commit or worker dispatch |

The oracle checks the model. Production conformance still needs process and
filesystem tests. See the [MCP approval](../../mcp/README.md),
[save](../../save/README.md) and [trigger](../README.md) models for adjacent
failure cases. This model assumes a fixed workspace and a single selected
path. It abstracts away aliases, authentication, SQL internals, actual time
and the contents of task output.
