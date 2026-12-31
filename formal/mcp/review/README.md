# Local proposal review

## Acceptance and refusal

Open a list for one workflow with an edit in its first row, a repair in
another and a foreign proposal in the same private store. Only the two
local proposals may appear. Change the order in another process. Selecting
the rendered first row must still open its exact edit. Refresh while the
confirmation is open. The new first row is now the repair. It needs its own
review and confirmation. Repeat the refresh with an unreadable list, then
restore access. The previous confirmation must stay disarmed. Repeating
the first touch cannot grant or revoke. Repeating the last touch cannot
run a workflow.

A clean editor may approve the exact reviewed bytes. Leave the file and
journal unchanged until a separate MCP request. A dirty draft, different
editor base, changed file, changed workspace or stale repair revision or
evidence must block approval when observed at confirmation. A stale
workflow can still have its precise proposal withdrawn. Expiry, retirement,
changed proposal bytes or a changed approval bit during the store wait must
block the update. In particular, an open withdrawal of a pending proposal
cannot silently withdraw a grant another terminal just issued.

Workspace identity covers a new file too. Open the editor through a
directory alias, review a creation, then redirect the alias to a different
directory where the name is also absent. Confirmation must fail. The
model abstracts this as a workspace change. The [PTY regression](../../../tests/approval_races.py)
tests actual directory resolution and checks the grant bytes.

Race a human save after the final file observation. A grant may still be
published. A later request for the edit must check its base again. A
recovery request instead checks the approved saved run and its evidence.

## Check and bounds

Run `nix develop -c ./formal/mcp/review/check` at the repository root.
Add `--traces` to see the counterexamples. There are no generated
fixtures. TLC 2.19 found 1,944 distinct states and 3,307 distinct labelled
non-idle transitions. [The oracle](oracle.py) enumerates complete input
histories and inserts interference at each possible cut. It computes
eligibility using concrete editor and file bytes, workspace identity,
journal records and a private ticket. The checker compares the entire
labelled relation, including refusals.

[Operator.tla](Operator.tla) follows the first visible position through
one possible reorder and one refresh. This exposes both an edit and a
repair at the same position. A new run shares the edit's exact source
check. A third candidate belongs to another workspace. Each selected
proposal can initially be pending or approved. One extra tap can repeat
each of the two interactions. One external change can intervene. A new
version with the same ID and payload can even replace the listed ticket
before its detail opens. Refresh may interrupt any browsing prefix before
that change. Failure to load the list ends this review. A single
perturbation after selecting isolates each check by holding the others
equal.

Weak fairness of `Progress` assumes the operator eventually proceeds or
leaves, the store responds and the independent use check can finish.
Reordering, refreshing and repeated inputs are bounded. Every interaction
settles. No fairness assumption forces approval or a successful admission.

## Production mapping

| Transition | Rust boundary and obligation |
| --- | --- |
| List, reorder, open | [The local interface](../../../src/mcp/proposal/operator.rs) filters the workspace and direct file. A row owns a complete [Selection](../../../src/approval.rs). Its checksum binds issuance, file and directory identities, approval state, ID and payload. Reopening a replaced row must fail. |
| Arm, repeat, refresh, cancel | [The editor](../../../src/ui/proposals.rs) keeps the selected review through a separate confirmation. Returning to the list must clear that confirmation before the fallible read. Repeating an initial gesture cannot count as the final confirmation. [The PTY tests](../../../tests/approval_ui.py) exercise actual keys and taps. |
| Confirm | Local `Review::resolve` checks the workspace. Allow requires a complete review, a clean current editor and a fresh [description](../../../src/mcp/proposal.rs). An edit must still reproduce its exact result. A repair must match its saved revision and evidence. Revoke skips the draft and workflow checks. |
| Publish, echo | Under the private lock, `Selection::resolve` compares the live record with the selected version and expected bytes. It can grant once or remove that exact proposal. A repeated final tap changes no ticket and cannot dispatch. |
| Finish | A separate MCP request may use an issued grant. [Edit](../../../src/mcp/edit.rs) checks its base. [Execution](../../../src/mcp/run.rs) rechecks a start or the retained repair evidence. [The admission models](../README.md) cover consumption, duplicate requests and later writer races. |

The model treats a reviewed description as complete. The actual panel
disables approval if it cannot display or verify the whole action.
`Finish` abstracts a single independent eligibility check. It does not
count child processes or external effects. A withdrawn or denied
interaction ends without using any independent approval that another
operator might have issued. The model assumes a trusted private store,
stable identities, an observed workspace at confirmation and again at
use, and a responsive file system. It does not prove rendering, checksum
properties, persistence after power loss or atomicity across stores.

## Negative controls and one real race

The check requires the predicted violation and TLC exit status for all
22 mutations. They cover foreign and replaced rows, opening or updating
by a live index, carrying consent through a successful or failed refresh,
repeated gestures, each of the six grant freshness checks, refusing
revocation on stale content, each of the five store checks, premature
launch and skipping a use check.

With the `bit` mutation, confirming withdrawal of a pending ticket,
granting from another terminal and then acquiring the lock permits a
stale withdrawal. The production check compares the approval state as
part of the exact selected version.

The additional `NoLateSave` counterexample uses the correct model.
Confirmation can succeed, another writer can save a spacing change and
the private header can still be published. A ticket records permission
for its own snapshot. Publishing it performs no work. Rechecking the
bound action at use prevents that stale edit from being applied.
