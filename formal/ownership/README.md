# Run ownership and crash recovery

Run `nix develop -c ./formal/ownership/check` from the repository root.
Add `--traces` to see every counterexample. TLC 2.19 checked 14,079
generated states, 5,367 distinct states and depth 35 in [Safe.cfg](Safe.cfg).
It also found the four expected failures below.

[Ownership.tla](Ownership.tla) follows one operation in a durable run with
two competing clients and up to three attempts. The bound includes the
initial attempt. It limits the search only. The [retry model](../retry/)
covers dependencies between operations.

- A single holder checks the requested revision under the lock. Each
  journal change increments the revision. The lock stays held across the
  intent commit, child launch and outcome commit.
- Each launch has a distinct committed attempt. Only a successful commit
  publishes a value, identified here by the attempt number.
- A crash releases the lock. The child can still finish. An owner that
  finds an abandoned intent records `unknown`, whether the crash happened
  before launch or after the effect. It cannot infer which from the journal.
- Only an explicit request can resolve `unknown`. Validated success publishes
  the value. Failure permits a separate retry request. Leaving the attempt
  unresolved keeps launches stopped.

## Counterexamples

The controls use at most two attempts. Each checks its named invariant
alone so TLC reaches the actual failure.

| Control | Witness | Invariant |
|---|---|---|
| [Race](Race.cfg) | A acquires the lock, then B enters before A releases it. | `Exclusive` |
| [Early](Early.cfg) | A starts a child while the journal still says `ready`, attempt zero. | `IntentFirst` |
| [Stale](Stale.cfg) | A reads `unknown` at revision 2. After resolution and a second crash, a request for revision 2 is admitted against `unknown` at revision 5. | `Current` |
| [Replay](Replay.cfg) | The child succeeds. Its owner dies before publishing. Recovery records `unknown`. Automatic replay performs the effect twice with no operator request. | `NoReplay` |

## Assumptions and implementation checks

Weak fairness of `Progress` assumes a client eventually performs recovery,
admitted operations advance, and children eventually stop. Reads only
advance to newer revisions and the attempt budget is finite. Quiescence
means no holder or running child remains and the status stays within
success, failure or unknown. It requires neither an operator decision nor
a successful result. A crash before the first write or after a final
commit leaves the durable state unchanged and is folded into stuttering.

The model assumes cooperating clients, atomic durable commits, a lock
released on owner death, and truthful reconciliation after external work
has stopped. Each success represents one effect and each failure represents
a safe retry. Shell commands can make partial changes even on failure.
Weave cannot guarantee exactly-once effects for arbitrary commands.

[Rust](../../src/recovery/journal.rs) uses even revisions for committed
changes. An abandoned owner maps to the odd revision between commits. A
shared lock and a pinned read transaction let multiple readers observe this
without writing. A writer holds the exclusive lock, rechecks the requested
revision and commits against the last even revision. Once all orphaned
attempts are resolved, starting work requires a separate decision.

[Exercise real processes](../../tests/recovery.py) against the same run. Race two writers and reject a
stale resolution after a second crash. Kill the owner before launch and
after a child writes a marker. In both cases reopen, check that recovery
starts no child and verify the marker count. Exercise both resolutions,
a subsequent retry and a rejected success with an invalid value. Check
that no node in the run starts while any intent remains unresolved.
