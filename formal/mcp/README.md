# One approval, one admission

## Acceptance and refusal

Start two servers with the same operator-selected workspace, direct-child
workflow and private state directory. Preview a proposed extension to the
phone sketch. Let the operator approve its exact base bytes and replacement.
Either server can accept that grant once. After a human saves even a spacing
change, the old proposal must leave the new bytes intact. Rebase the edit,
review it and issue a new grant to publish the replacement.

For [creating a new workflow](create/), the reviewed base is absence.
The same directory and exact name still matter when the server can
select a name per call. Even a writer ignoring the directory lock
must win if it occupies that name before publication.

For a run, drop the reply after the first launch. A second delivery, even
through a new process with a different JSON-RPC id, must launch nothing.
A new operator grant can admit another run of the very same snapshot. The
delayed old request must never spend that fresh grant. For a retry, a
concurrent change to the saved run's revision must block admission. A
cancellation accepted before dispatch cannot admit the cancelled request.
A cancellation after dispatch cannot undo effects or restore the grant.

Copy a pending proposal to a different private store. Attempting to approve
that copy must fail. Copy an approved record and spend the original. The
backup must never admit a second call under a different storage identity.

Hold another SQLite writer open, request an approved rollback and cancel
it while it waits. Releasing the writer must leave the original revision
and forward work intact. In a separate test, stop the journal and substitute
different retained records under the same run ID, workflow and revision.
Recovery must refuse to use that changed evidence.

## Model and comparison

Run `nix develop -c ./formal/mcp/check` from the repository root. Add
`--traces` for the counterexamples. There is no fixture to update.

[Approval.tla](Approval.tla) starts at a preview. The operator has issued
zero or one grant. Delivery 1 can differ in a single field. Delivery 2
matches the preview. Both can pass the preliminary review before either
claims the grant. The claim must be atomic across processes and durable
before use. A crash before claim is a refusal. After claim it consumes
the grant, even if no work started. The model counts **admissions**.
An admission can have zero, one or many external effects.

| Action | Target and snapshot | Last check before admission |
|---|---|---|
| Edit | Selected file, original bytes and proposed replacement | Compare original bytes under the [document writer lock](../save/). |
| Run | Selected file and approved workflow snapshot | Confirm the source after acquiring the SQLite writer. A later edit cannot change the selected plan. |
| Recovery | Saved run, arguments and retained records | Compare the reviewed revision and evidence under the [run owner lock](../ownership/). |

One competing change can invalidate the target between any two steps.
Publication and retry change their target. A fresh run leaves the workflow
unchanged, so it exposes the risk of repeating identical work. After the
first caller has stopped, lost its reply or received one, the operator
can explicitly approve another run under a distinct identity. Delivery 3
uses that new grant. There is no automatic renewal.

Weak fairness of `Progress` means eligible requests eventually advance or
are refused. Each call has finitely many steps. The competing change and
renewal can each happen at most once. All calls eventually settle without
assuming an operator issues a grant or that any work succeeds.

TLC 2.19 explored 1,282 distinct states to depth 12 in
[Safety.cfg](Safety.cfg). [The Python oracle](oracle.py) derives the
current grant and whether it was spent from the callers' histories.
It independently enumerates those histories and compares the entire set
of 3,375 labelled, non-idle edges with TLC at each check.

## Private copies

[Copies.tla](Copies.tla) follows one proposal ID through approval, consumption
and dispatch with one optional copy, taken while pending or approved. The
[private store](../../src/approval.rs) binds a record to the device and inode
of the state root, approvals directory and published file. The model varies
one component of one pair at a time. Each case holds the other checks equal.
A copied file restored to the original directory gets its turn after the
original dispatch. Other stores may act independently.

Re-reading before approval matters because publishing the approved version
binds it to its new file. Skipping the check on pending bytes could give a
foreign copy a valid local identity. The correct model refuses such approval
and refuses to consume a copied grant. It assumes a trusted owner and stable
identities. Rolling back the filesystem in place with **all** identities
intact can repeat an admission, as can recreating those identities by reuse.
The `restore` counterexample demonstrates that limit. A backup is not a
source of valid consent.

## Journal admission

[Admission.tla](Admission.tla) begins with one spent grant. Four first writes
cover creation, retry or resume, freezing forward work for rollback, and the
first hook intent when rollback is already frozen. A refusal spends the grant
without creating or changing a run. The model tracks logical run records.
Creating a database, opening locks and issuing provisional SQL are outside
that observable state.

* `Owner` checks the retained evidence under the owner lock. Two opaque
  identities distinguish the reviewed records from a stopped journal restore.
  [Scoped review](../../src/recovery/scoped.rs) uses the run summary, workflow,
  forward records and compensation records before preparing the repair.
* One source edit can race a fresh run waiting on SQLite. `Confirm` checks
  the file after the provisional insert. Only the chosen immutable snapshot
  matters beyond this read.
* `Admit` is the last cancellation load inside the [initial transaction](../../src/recovery/journal.rs),
  after obtaining SQLite write access and before `COMMIT`. A stop flag
  already set must abort the write. A stop arriving after the load can race
  the commit. This is the [stdio lifecycle](lifecycle/) dispatch point.
* One worker may finish successfully even as cancellation arrives. Its
  recorded result must survive. Reapplying the admission guard to later
  observation commits would lose results. No model promises an external
  effect occurs exactly once.

Weak fairness of `Progress` assumes enabled claims, writes and observations
eventually advance. Approval remains optional. The writer may refuse the
initial transaction. After admission, eventual recording assumes working
storage and no owner death. At most one stop and one changed input occur.
These checks impose no time bound on SQLite, notification delivery or
external commands. [Ownership](../ownership/) covers crashes and uncertain
outcomes. Separate subprocess tests exercise actual waits and process death.

TLC explored 84 states to depth 6 for copies and 110 to depth 9 for journal
admission. The [independent oracle](admission.py) follows the original store
and its backup separately, then derives journal state and cancellation timing
from event histories. It compares all 104 and 139 labelled non-idle edges,
respectively, against TLC.

## Deliberate faults

| Control | Witness |
|---|---|
| `action`, `workspace`, `target`, `snapshot`, `base`, `revision` | Omitting each equality separately admits a request whose corresponding field changed. |
| `missing` | A caller takes a non-existent grant. |
| `renewal` | The original owner stops. A late delivery takes the operator's second grant. |
| `race` | Two callers pass review and both claim the same grant. |
| `late` | The caller holds permission to start while the grant still appears unused. |
| `stale` | The human saves after claim. A caller still replaces the new bytes. |
| `cancel` | A stopped holder proceeds to dispatch. |
| `replay` | The reply is lost, the grant is restored and a duplicate starts the same run. |
| `Unfair` | With no progress assumption, queued deliveries can wait forever. |
| `device`, `inode`, `root`, `directory`, `file` | Omit one identity check. Both copies dispatch. |
| `approve_copy` | Approving copied pending bytes gives them a valid local binding. |
| `restore` | Restore all original identities after consumption and dispatch again. |
| `create`, `repair`, `freeze`, `hook` | Omit the last stop check on each first write. An early stop still changes the journal. |
| `source`, `evidence` | Admit a stale file after the writer wait or accept changed records at an equal revision. |
| `discard` | A late stop suppresses the commit of a successful worker result. |
| `late_commit` | A stronger property fails on the correct model. A stop can follow admission yet precede commit. |

The model assumes stable workspace identity, cooperating writers, a private
shared state store, non-reused grant identities and trustworthy snapshot
comparison. It abstracts the contents of one request at a time. It cannot
prove Rust serialization, pathname containment, filesystem durability,
transport delivery, process cancellation or a shell's behavior. Those
boundaries need executable tests, including owner death and two processes
competing for one grant. Equal original bytes after a change away and back
remain equivalent under the existing document conflict rule.
