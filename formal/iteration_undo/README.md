# Undo across loop iterations

Run `nix --offline develop -c ./formal/iteration_undo/check` from the
repository root. Use `--traces` to inspect counterexamples or `--update`
to regenerate [orders.tsv](orders.tsv) after a deliberate change.

[IterationUndo.tla](IterationUndo.tla) starts at the rollback boundary.
It assumes one writer, atomic journal commits and a settled forward run
with no unknown attempts. It projects two rounds onto four tasks in plan
order, dropping the decision and other steps without hooks.

| Slot | Example role |
| --- | --- |
| `seed` | Produce the initial value |
| `generate/@1` | Generation from the seed |
| `generate/@2` | Generation after feedback, skipped on early exit |
| `publish` | Consume the selected exit, skipped if there is none |

Retries of a hook keep its occurrence ID. The two generation slots share
a hook definition and have separate journal entries. There are eight hook
configurations and nine forward snapshots. These cover success, failure
at each position, early exit and no publication. The model does not check
how decisions are evaluated, how the expansion is built or which failure
triggers automatic rollback.

## Journal and process boundaries

| Model | Recovery operation in [recovery.rs](../../src/recovery.rs) |
| --- | --- |
| `Remaining`, `Issue` | `undo_order` scans the complete plan backwards. `compensate` commits a start for the next successful occurrence with a hook. |
| `Rollback` | Freeze the forward results or explicitly resume a frozen run. A failed entry remains verifiable until its replacement intent commits. No eligible hooks means no freeze. |
| `Apply`, `Record` | A hook can fail before or after applying an effect. Its result commits separately. Failure stops the worker. |
| `Stop` | Cancellation or a crash loses the worker. An outstanding intent then represents an unknown outcome. |
| `Resolve` | After the old process stops, verify the outcome. Confirm with `--undone` or mark an unknown attempt `--failed` before a separate retry. |

The checks require every confirmed undo to stay recorded, even across
crashes and explicit retries. Each earlier hook waits for all eligible
later occurrences. Completion covers every required occurrence. Both
the worker and the operator may record a confirmation.

**A recorded failure can follow a real effect.** The model counts completed
external effects per slot, saturating at two. Only the operator can consult
this evidence. `Safety` assumes accurate resolution and retries only after
checking the effect is absent. `Confirmed` allows blind retries of failures
and still checks that a confirmed hook never runs again. `Blind` shows how
the same retries can duplicate an *unconfirmed* effect. Real hooks can
also have partial effects. Use idempotent commands or verify external state.

A worker eventually stops under weak fairness of its actions, which
assumes that calls return or are interrupted. Eventual completion after
freeze further assumes that failures and crashes cease and that an
operator keeps resolving and resuming. `Abandoned` drops the operator
assumption. Other negative controls forget an acknowledgement, collapse
two occurrences into one, run a skipped hook, undo oldest first or replay
an unresolved intent. Each control must fail the named check.

## Rust fixture

Each of the 72 tab-separated rows gives four outcomes in plan order
(`S` success, `K` skipped, `F` failed, `B` blocked), four hook bits in the
same order and the observed acknowledgement IDs separated by commas.
A dash means no hooks ran. For example, `SSSF` with `1111` yields
`generate/@2,generate/@1,seed`. Compare the full order and each suffix
after recording the corresponding prefix. A failed next hook stays at
the front until confirmed.
