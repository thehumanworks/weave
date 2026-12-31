# Source occupancy across recovery

## Acceptance cases

Prepare a retry of failed trigger run A. While it waits for the journal
writer, admit delivery B for the same source. The retry must leave A
unchanged. Reverse the order and B must be refused. Interrupt the winner.
The source stays occupied until an operator settles the interruption.
Once released, a new explicit attempt can succeed.

Repeat with rollback, retrying a failed hook, or confirming that hook via
`resolve --undone` while earlier hooks remain. The last case moves from
`rollback_failed` to `rollback_interrupted` without launching a process.
It also needs the source. Another source can proceed concurrently.

Replay a saved trigger event with `retry --all`. Its new run occupies
the same source, even though the delivery receipt still identifies the
original run. Replace the journal selected by a foreground dispatcher
during the writer wait. An observed mismatch disarms the dispatcher,
including after restoring the original journal.

## Scope

Run `nix develop -c ./formal/triggers/check-repair`. Add `--traces` to see
the expected failures. [Repair](Repair.tla) models two independently
claimable trigger rows, two possible source relationships and one pending
request per row. A replay uses a third, fixed settled parent. This keeps
its parent lock separate from the row under repair. Manual runs of the
saved sample are outside this rule.

The source is the selected workflow in its original workspace. The
writer checks other trigger origins for `running`, `rolling_back`,
`interrupted` and `rollback_interrupted` in that scope. A refusal leaves
the rows and receipt unchanged. Outcomes for an occupied row can always
be recorded. A settled row may be repaired again. Leaving an interruption
assumes an explicit eligible decision, with unknown effects reconciled
before more work. Weak fairness requires a pending writer to answer.
Neither completion nor operator repair is guaranteed.

The model assumes one trusted journal, atomic transactions, valid
requests and successful I/O aside from the modeled refusals. A single
observed mismatch of the foreground session's directory or journal
identity disarms it. Unobserved swaps, inode reuse and restoring content
in place are outside this check. [Ledger](README.md) covers redelivery
and forgetting. Actual SQLite behavior, Rust and child effects still
require integration tests.

TLC 2.19 found 628 states. The [oracle](repair_oracle.py) enumerates legal
row pairs directly and derives occupancy and receipt ownership. All 2,262
labelled transitions agree.

| Controls | Witness |
|---|---|
| `retry`, `rollback`, `hook`, `resolve` | Reactivate A after B takes the source. |
| `delivery`, `fresh`, `precheck` | Admit B over A, or let both rely on earlier checks. |
| `running`, `rolling_back`, `interrupted`, `rollback_interrupted` | Omit an occupying status. |
| `receipts`, `steal` | Miss an active replay in a receipt-only lookup, or move the parent's receipt. |
| `global` | Refuse an unrelated source. |
| `pin`, `rearm` | Admit on a changed journal or resume a disarmed session. |
