# Selective retry and fresh runs

Run `nix develop -c ./formal/retry/check` at the repository root. Add
`--traces` to see all five counterexamples. After a deliberate change,
use `--update` and review the [fixture](transitions.tsv) diff.

[Retry.tla](Retry.tla) uses [Diamond](../Diamond.tla) for the immutable
plan, two worker slots, launches, outcomes and fresh reset. TLC explores up
to two logical runs with up to two retries each. This covers retrying each
failed reviewer in turn, repeated failure and retry after a fresh run.
These bounds only limit exploration. TLC 2.19 generated 2,148 states and
found 1,134 distinct states.

- A command requires quiescence. Every step must have succeeded (S), failed
  (F) or become blocked (B). For retry eligibility F also covers cancellation.
- Retry reopens the named failure or all failures by default. It resets
  their launch counters and consumed inputs. It reopens blocked descendants
  only where no retained failure remains upstream. Successes keep their
  values, inputs and launch counts in the same run.
- Fresh increments the run ID. All steps become pending (P) with empty
  input histories. The model keeps old results visible to test isolation.
  Each launch (R) must consume the successful value of each named parent
  from the current run.

[Check.cfg](Check.cfg) checks each transition against the requested name.
The blocking invariant checks direct parents independently of the retry
code's transitive closure. Weak fairness for launches and completions gives
eventual quiescence after the last command. Each attempt has finitely many
launches and each worker must deliver one outcome. No command or successful
outcome is required. The model assumes a single owner of a fixed plan.
Storage, locking, interrupted writes and cancellation delivery need separate
tests.

## When a retry can trigger automatic rollback

[Automatic.tla](Automatic.tla) reuses the scheduler for one logical run
and up to two retries. TLC 2.19 checked 11,136 distinct states over both
failure policies and all 16 hook sets. The last outcome freezes the run
for automatic rollback only if all of these conditions hold.

- The workflow opts in and at least one successful step has a hook.
- Every step is terminal and the scheduler sees no stop request in this invocation.
- A worker failed during this invocation. An early failure counts even
  if a successful sibling returns last.

The scheduler remembers worker failures until the invocation ends.
The invariant independently compares failures at the end with those
present just after selecting work. Retrying the same step and failing
again counts as a new failure. A retained failure alone leaves the run
open for another retry. After rollback begins, forward work stays frozen.

Recovery folds a crash and one reconciled intent into a single transition.
An operator's `resolve --failed` can leave the run failed. It never starts
automatic rollback. If pending work remains, resume starts a new invocation
and only subsequent worker failures count. Cancellation is sampled at the
final outcome. A cancelled worker remains distinct from ordinary failures
across scoped retries. A cancellation retained from an earlier invocation
cannot suppress the policy on a new failure. The model omits signal timing and multiple unknown
intents. The [ownership](../ownership/) and [compensation](../compensation/)
checks cover recovery and hook execution separately.

## Negative controls

| Mutation | Witness in diff, claude, codex, pi order |
|---|---|
| [Ignore a retained failure](Pending.cfg) | `SFFB → SFPP → SFRP → SFSP` can stutter forever. After retrying Codex, Pi still needs the failed Claude result. TLC checks liveness with deadlock detection disabled. |
| [Restore a sibling by name](Stale.cfg) | Run 1 and a fresh run 2 both reach `SFSB`. Retrying Claude gives `SPSP → SRSP → SSSP → SSSR`. Pi reads Claude from run 2 and Codex from run 1. Checking consumed inputs alone lets TLC reach the bad launch. |
| [Retry every failure for a named request](Unselected.cfg) | Retrying Codex at `SFFB` gives `SPPP`. Only Codex should reopen, giving `SFPB`. |
| [Count a retained failure](Retained.cfg) | Only Codex has a hook. With automatic rollback enabled, `SFFB → SFPB → SFRB → SFSB` wrongly freezes the run and would undo the successful Codex repair. Claude failed before the retry. |
| [Count a retained stop](Cancelled.cfg) | With a hook on Diff, Codex fails, then Claude is cancelled. Retry only Codex and let it fail again. Requiring zero cancelled steps would leave Diff in effect despite the new failure. |

## Comparing Rust with TLC

Each row records the state before a command, the command, its argument
and the state immediately after settling, before launching workers.
A dash means no argument. The sorted projection contains six fresh,
five default retry and six named retry decisions.

Exercise all six terminal states reachable in the [scheduler fixture](../transitions.tsv).
Try fresh, default retry and every step name. Compare the set of accepted
transitions with the full TSV. Rejected commands should leave state intact.
Check that a second retry after `SFFB → SFPB → SFRB → SFSB` reopens Pi when
retrying Claude. For cancellation, map C to F only in the projection.
Repeat with automatic rollback and a hook only on Codex. Assert that the
hook never runs during the successful repair and Claude can still retry.

The TSV omits identity and payloads. Use distinct output bytes per run and
count launches separately. In the stale witness, both inputs to Pi must
come from run 2 and only Claude and Pi should start during the retry.
The [real-process checks](../../tests/recovery.rs) include both automatic
rollback counterexamples, a dependency used solely as a package gate,
and a cancelled sibling left at attempt zero.
