# Foreground trigger admission

## Acceptance cases

Arm two foreground dispatchers for one saved source in the same workspace.
Present the same scheduled UTC minute or webhook delivery ID to both.
At most one new run may appear. The delivery receipt and pending run must
appear together, before a child can start. Lose the reply, restart the
dispatcher and deliver the same ID again. The original ID must remain spent,
even if an operator has forgotten the run.

Hold one run open. A different webhook delivery gets a retryable busy
response. A due schedule reports a missed occurrence. Neither queues work.
An abandoned run pauses new admissions for that source until an operator
repairs or safely forgets it. Another workspace or source can proceed.

Change the selected file while a writer waits, or stop the dispatcher before
the last admission check. Expect no receipt, run or launch. Restoring the
original bytes after an observed mismatch must not rearm the dispatcher.
A change after that check may race the commit. The resulting run must still
use the approved snapshot.

Hold the journal writer, then close the foreground reader without sending
the listener a signal. A hangup visible when the writer is finally
acquired must prevent a new receipt, run and launch. Losing the reader
after the poll can race the remaining checks.

## Contract and bounds

Run `nix develop -c ./formal/triggers/check` from the repository root. Add
`--traces` to inspect every expected counterexample. No fixtures are stored.

[Guard](Guard.tla) follows one foreground operator session and one trigger
offer. It models missing consent, an unapproved trigger or options, and
one change to the workspace identity, selected source or exact file bytes.
The last admission check follows the SQLite writer wait. A detected stale
selection disarms the session, even across a restore and a second offer.
An unobserved edit away and back leaves equivalent bytes. Consent cannot
be recovered from a receipt.

One reader disconnect can occur independently of an explicit stop.
[Session::offer](../../src/listen.rs) polls for hangup inside the
[admission callback](../../src/recovery/delivery.rs), with the writer
already held. A refusal there rolls back the provisional inserts.
`Probe` models that observation, then `Check` checks the selection and
stop flag. This ordering matters. A PTY can lose its master without a
signal, and a disconnection after the observation can precede commit or
dispatch. The model assumes the hangup is detectable. It does not model
OS-specific poll flags, a descriptor whose peer is merely slow, or when
the supervising process runs again. The [feedback model](feedback/)
checks stalled output separately.

One stop can race this check, the commit or the final dispatch decision.
A stop before admission prevents the commit. A later stop can still leave
a receipt and a pending run. Dispatch represents permission to start work.
Once granted, cancellation can race the actual launch. The immutable
snapshot includes only the reviewed workflow. External input files and
agent environments can still change.

[Ledger](Ledger.tla) composes two eligible offers at that boundary. Run IDs
are 1 and 2. Ten cases include identical minutes and webhook IDs, plus
one-field changes to time, delivery ID, trigger, kind, workspace, source,
body or approved file bytes. Check the receipt first, then occupancy.

* The unique receipt key consists of workspace identity, source name,
  trigger, kind and UTC minute or webhook ID. A different body on a spent
  ID conflicts. A newly approved file version still sees the spent key.
* `checked` holds the exclusive writer. A failed transaction publishes
  neither record. `Commit` atomically creates the receipt, run header and
  pending results. `Dispatch` represents one worker intent. A settled run
  may lose its reply. Forget removes run data and preserves the receipt.
* Occupancy spans trigger admissions for the same workspace and source.
  Independent manual starts and retries of completed runs are outside this
  model. Losing the owner before worker intent leaves interrupted work.
  Loss afterwards can leave an unknown effect. Both hold the slot. Only
  explicit local repair or safe deletion frees it. Unknown effects require
  reconciliation first.
* A busy webhook can be offered again from outside after the slot clears.
  A missed schedule has no catch-up transition. Neither refusal writes
  a receipt. A separate dispatcher could still offer the same minute
  after the slot clears. Neither model generates events or runs the graph.

Weak fairness of `Progress` assumes enabled checks and journal operations
eventually proceed or fail, and admitted work finishes or loses its owner.
Quiescence allows unresolved interruptions. No operator repair is assumed.
The [ownership model](../ownership/) covers effect reconciliation.

These checks assume one trusted private journal, stable workspace and
delivery identities, cooperating writers, atomic durable commits and a
correct upstream decision that an event is due and authorized for delivery.
They do not test HTTP, authentication, clock rules, filesystem races, SQLite
durability, CLI behavior or the Rust implementation. Replacing the journal
with an older copy, deleting receipts or using independent state directories
can admit a delivery again. External effects can occur more than once.

TLC 2.19 explored 208 distinct guard states and 754 ledger states.
[The Python oracle](oracle.py) crosses the guard observations, then derives
durable rows from the two workers' histories using concrete event tuples.
All 384 and 1,639 labelled non-idle transitions respectively agree with TLC.

## Expected counterexamples

| Control | Witness |
|---|---|
| `consent`, `selector` | Admit without consent or for an unapproved trigger. |
| `workspace`, `source`, `bytes` | Skip one part of the last source check. |
| `rearm`, `reread` | Undo a disarm on restore, or substitute a later snapshot after approval. |
| `cancel`, `launch` | Ignore a stop before admission or before dispatch. |
| `reader` | Proceed past the writer wait despite a hangup and no explicit stop. |
| `hangup` | On the correct model the reader can disappear between the poll and the source check. |
| `late` | On the correct model a stop can follow the final check and precede commit. |
| `race` | Replace atomic uniqueness with two independent reads followed by inserts. |
| `reply`, `forget` | Ignore a spent key after losing a reply, or delete it with the run. |
| `body`, `snapshot` | Include mutable bytes in the key and admit a duplicate. |
| `split`, `early` | Publish the run without a receipt, or dispatch before publishing either. |
| `busy`, `orphan` | Allow overlap while another run is pending or its effect is uncertain. |
| `catchup` | Resubmit a missed minute after the previous run releases the source. |
