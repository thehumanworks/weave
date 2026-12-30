# Scheduler model

Run `./formal/check` from the repository root. It uses `tlc` on PATH or
fetches a pinned TLA+ package with Nix. It checks safety and liveness
separately, demands the expected counterexamples and compares TLC's transitions
with [the Rust test fixture](transitions.tsv). Use `./formal/check --traces`
for the full counterexamples. After an intentional model change, regenerate
with `./formal/check --update` and review the diff.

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
