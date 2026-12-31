# Scheduler model

Run `./formal/check` from the repository root. It uses `tlc` on PATH or
fetches a pinned TLA+ package with Nix. It checks safety and liveness
separately, demands the expected counterexamples and compares TLC's transitions
with [the Rust test fixture](transitions.tsv). Use `./formal/check --traces`
for the full counterexamples. After an intentional model change, regenerate
with `./formal/check --update` and review the diff.

The runner assigns a private Java temporary directory for each full check.
[TLC 1.7.4 extracts standard modules](https://github.com/tlaplus/tlaplus/blob/v1.7.4/tlatools/org.lamport.tlatools/src/util/SimpleFilenameToStream.java#L222-L245)
with shared names. On 2026-12-31 two concurrent checks on macOS produced
an unexpected end of file in TLC.tla. Isolation keeps both independent.

## Conditional execution and files

* [Decision selection, competing guards and active joins](branch/README.md)
* [Counted loop membership and outgoing wires](region/README.md)
* [Counted repeats, feedback and final publication](repeat/README.md)
* [Bounded feedback, start limits, interruption and committed choices](iteration/README.md)
* [Repeated effects, recovery and compensation](iteration_undo/README.md)
* [Workflow files, naming conflicts and crash boundaries](browser/README.md)

See [control-flow invariants](../docs/control-flow.md) for how these abstractions map to the compiler, scheduler and journal. Each model lists its own assumptions, bounds and deliberately broken variants.

## Scope

[Diamond.tla](Diamond.tla) models two consecutive invocations of the same
validated graph. A single owner serialises starts and terminal outcomes.
Two slots allow either reviewer to start or finish first. Every running
node can succeed or fail, including the root and the join. A failure blocks
all pending descendants in the same step. Each path has at most two edges.

```text
       ┌─ claude ─┐
diff ──┤          ├── pi
       └─ codex ──┘
```

The model keeps the last successful value visible across resets to exercise
stale data. Values identify the source and invocation. A start records the
exact mapping it consumed. Partial stdout has no effect on scheduler state.
The model assumes one delivered outcome per launched process. Process I/O,
duplicate or late messages, cancellation, cause text, graph validation and
larger graphs need separate implementation tests.

- [Safety](Safety.cfg) checks state types, at most one launch per node per
  run, publication only on success, exact fresh inputs and immediate blocking
  with a failed or blocked prerequisite. It also checks for deadlocks. Only a
  finished second run has an explicit idle step.
- [Liveness](Liveness.cfg) checks that every ready node starts in its own run
  and both runs eventually finish. Weak fairness applies to launching,
  receiving outcomes and resetting between runs. Each group has finitely
  many non-idle steps, so other nodes cannot starve a ready node forever.
  These assumptions require a fair scheduler and finite work or enforced
  deadlines. No assumption requires a successful outcome.

TLC 2.19 explored 189 generated states, 110 distinct states and depth 18
in each positive check. The liveness check evaluated nine temporal branches.

## Reproduced counterexamples

State letters follow `diff claude codex pi`. They stand for pending (P),
running (R), succeeded (S), failed (F) and blocked (B).

| Configuration | Mutation | Witness |
|---|---|---|
| [Stale](Stale.cfg) | After a successful first run, let an old Claude result mask a failure in run 2. Check `FreshInputs` alone so TLC can reach the bad start. | `SSSS → PPPP → … → SRRP → SFRP → SFSP → SFSR`. Pi consumes Claude from run 1 and Codex from run 2. |
| [Pending](Pending.cfg) | Lose the blocking notification when Claude fails while Codex runs. Disable the deadlock shortcut so TLC checks termination itself. | `SRRP → SFRP → SFSP` then stuttering forever. Pi is pending, no work is enabled and weak fairness still holds. |

The correct suffix is `SRRP → SFRB → SFSB`. Pi is blocked before Codex returns.

## Comparing Rust with TLC

TLC emits one tuple per enabled action. The check sorts and deduplicates
the tuples after projecting away history and invocation number. The 22
states and 36 transitions include six resets and omit final idle steps.
Each row has four tab-separated fields with no header.

```text
SRRP	fail	claude	SFRB
SFSB	reset	-	PPPP
```

Compare all enabled actions and successors from the Rust scheduler with
the fixture, starting at `PPPP`. A reset means constructing a new invocation.
The projection checks control flow. The full TLA+ checks retain provenance,
and integration tests must check actual bytes and launch counts across runs.

## Checking worker limits and cancellation in Rust

A [second state search](../src/engine/conformance.rs) exercises the Rust
methods directly. It enumerates the 64 subsets of the six forward edges
among four vertices. Every simple four-node DAG has such a topological
ordering. It compiles each graph and independently checks input bindings
and readiness against the original adjacency matrix.

For one through four workers, the search tries every enabled start,
successful and failed return, and a permanent stop at every nonterminal
state. It checks that terminal states stick, every blocked node has a
failed, cancelled or blocked parent, capacity holds and no active state
is stuck. A stop prevents new starts. Pending nodes whose inputs are ready
become cancelled, and failed prerequisites still explain blocked work.

The nonnegative rank is twice the number pending plus the number running
plus one if no stop has occurred. Every non-idle transition must decrease
it. Progress therefore needs workers to report and the scheduler to take
enabled actions. This check assumes a single owner and a monotonic stop
request. It cannot prove signal delivery, callback behaviour or OS timeouts.

Run `cargo test --locked --lib all_small_dags -- --nocapture`. The search
visited 22,952 states across graph and capacity choices and checked 45,962
actions. During cancellation, completed successes remain available. The same
search checked 17,848 valid default or named repair choices across the
reachable terminal states. It used the original adjacency matrix to
recompute eligibility, checked blocked causes and completed all newly ready
work. The figure includes repeated cases at different capacities.

### Durability and recovery

The same check runs six additional bounded models. Each explains its
assumptions, expected counterexamples and how its decisions map to the engine.

* [Save](save/README.md) covers a complete JSON image, publication under
  the writer lock, crash durability and a failed directory sync.
* [Media](media/README.md) checks private file durability before committing
  a descriptor, atomic output publication and recovery after a lost acknowledgement.
* [Ownership](ownership/README.md) covers exclusive claims, intent before
  launch, orphaned effects, revision checks and manual reconciliation.
* [Retry](retry/README.md) extends the diamond to selective retry, retained
  failures and full restart. [Automatic](retry/Automatic.tla) distinguishes
  new failures and stop requests from those retained across a repair.
* [Compensation](compensation/README.md) covers reverse dependency order,
  stopping after an uncertain hook and the limits of progress without an operator.

These are separate abstractions. TLC does not simulate SQLite, the kernel,
the filesystem or a real command. See [the recovery design](../docs/recovery-design.md)
for the checks required at those boundaries.

## MCP approval

The [one-use operator approval model](mcp/README.md) checks proposal binding,
a concurrent writer, cancellation, crashes, lost replies and duplicate delivery.
An independent Python oracle enumerates transitions. The check also requires
the predicted failures from broken authorization and progress assumptions.

The [creation model](mcp/create/README.md) adds an absent destination, a
competing first save, file selection per call and a lost reply followed by
removal and redelivery. Its oracle checks 753 states and 1,569 transitions.

The [editor review model](mcp/review/README.md) covers two tickets, stale
rows, refresh failure, confirmation, a competing operator and a changed
source. Its independent oracle compares 3,307 transitions over 1,944
states. A late save can follow the final review check. Consumption and
admission still check the approved work.

The [stdio lifecycle model](mcp/lifecycle/README.md) covers one busy slot,
two request IDs, cancellation, absolute deadlines and output in transit.
It checks draining after a stop under weak fairness. The independent oracle
compares 3,792 transitions over 1,017 states. A stronger assertion about
messages arriving after cancellation fails even on a correct server.
The kernel can deliver bytes that were already sent. Real subprocess tests
also keep an SQLite writer busy while cancelling, delay reads under pipe
pressure and kill the owner before reopening a saved run.

The [private copies and journal admission models](mcp/README.md#private-copies)
check copied grants, restored revisions and cancellation while a writer
waits. Their independent oracles compare 84 states and 104 transitions for
copies, and 110 states and 139 transitions for admission. A cancellation
after the last guard can race a commit. An operator who restores the entire
machine to an earlier state can also restore its authority.

## Terminal review

The [saved review model](review/README.md) covers inspection, preview,
explicit confirmation and owner checks for recovery and reconciliation.
It distinguishes an old revision from a journal with different retained
values at the same revision. Its independent oracle checks 1,735 transitions
over 737 states. A deliberate whole-state restore illustrates the limit of
local evidence and the need to verify uncertain external effects.

## Trigger admission

The [trigger models](triggers/README.md) check foreground approval while a
writer waits and the transaction that reserves a delivery with a pending
run. Their independent oracles cover 208 states and 384 transitions for the
approval guard and 754 states and 1,639 transitions for the receipt ledger.
They do not model network framing, wall-clock rules or external effects.

The [Activity model](triggers/activity/README.md) compares 3,008 states
and 4,375 labelled transitions. It checks scoped blocker discovery,
owner loss, paging and revalidating a selected revision. The
[feedback model](triggers/feedback/README.md) checks two attempts around
one admission, optional notices and partial writes. Its oracle compares
5,182 states and 6,576 labelled transitions. Real PTY and pipe checks
live in [trigger_feedback.py](../tests/trigger_feedback.py).

The [foreground confirmation model](triggers/consent/README.md) checks
terminal ownership, one immutable selection and the waits before readiness.
Compare 1,062 states and 3,432 labelled edges and inspect the 29 mutants
and one deliberately false boundary in
`nix develop -c ./formal/triggers/consent/check --traces`.

The [UTC clock model](triggers/README-clock.md) covers the ready dates,
high-water mark, missed minutes, backward jumps, the admission limit and a
final time check after the writer wait. Check 896 states and 9,596 labelled
edges with `nix develop -c ./formal/triggers/check-clock`.

The [trigger recovery model](triggers/README-repair.md) compares 628 states
and 2,262 labelled transitions. It includes reentry during retry, rollback
and reconciliation, recorded event replays and observed journal replacement.
Use `nix develop -c ./formal/triggers/check-repair --traces` for all sixteen
negative controls. The real-clock and transaction tests are separate.


The [proposal and delivery model](triggers/coauthor/README.md) compares
195 states and 384 labelled transitions. Run
`nix develop -c ./formal/triggers/coauthor/check --traces` to see twelve
broken policies and the possible edit between the last source check and
a journal commit. A consumed approval cannot be used again. Before
consumption, an exact restoration can make the same grant usable.
The listener retains the snapshot it checked for the admitted run.

## Terminal taps

The [touch model](touch/README.md) compares hit areas and gesture sequences
with an independent enumeration, including a worker finishing between
presses, a dirty file switch and a failed save. Run
`nix develop -c ./formal/touch/check --traces` to inspect counterexamples.
Compare actual Rust hit targets in `src/ui/tests/touch.rs` and the executable
in `tests/touch_effects.py`, `tests/draft_safety.py` and `tests/starters.py`.

The [resize model](resize/README.md) checks the passive pause while a
destructive action is under review. Two dimension changes include a return
to the original layout. The independent replay checks 924 states, 7,084
labelled transitions and 23,756 rendered cells. Inspect the 17 mutations
and boundary witness with `nix develop -c ./formal/resize/check --traces`.
Check real file, worker and journal outcomes in `tests/resize_safety.py`.

The [keyboard model](keys/README.md) checks that pressing Run again can
inspect a result while leaving the worker alone. Interrupts, resizing and
late worker completion preserve a pending field and its cursor. The
independent oracle checks 246 states and 1,600 transitions. Nineteen
mutations break the contract. One intentionally false restriction forbids
a deliberate second launch after review.

The [reflow model](reflow/README.md) checks repeated presses when resizing
moves a new action under the previous gesture. An independent oracle checks
450 states, 4,800 edges and 50,244 ordered layout changes. Run
`nix develop -c ./formal/reflow/check --traces` and compare
`tests/reflow_taps.py` with the real terminal.

The [decision model](decisions/README.md) covers paste delimiters at the
4 MiB boundary, disarming a held action and held keys across file changes.
An independent oracle checks 701 states and 5,581 edges. Compare fourteen
broken variants in `nix develop -c ./formal/decisions/check --traces`
and the executable checks in `tests/decision_input.py`.

The [comparison model](combine/README.md) checks a human draft, a
concurrent writer and the explicit application of compatible changes.
The oracle checks 1,712 states and 20,623 labelled transitions. Run
`nix develop -c ./formal/combine/check --traces` for 25 safety failures
and a stuck writer. The model assumes conflict classification. The
typed merger tests live in `src/document/combine/tests.rs`. Exercise the
terminal, saved bytes and MCP subprocess in `tests/draft_review.py`.
