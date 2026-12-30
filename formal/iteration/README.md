# Bounded feedback and recovery

Run `nix --offline develop -c ./formal/iteration/check` from the repository
root. Add `--traces` to inspect counterexamples or `--update` to refresh the
[transition fixture](transitions.tsv) after an intentional model change.

[Iteration.tla](Iteration.tla) follows one immutable run. Each row represents
one occurrence of the loop body in a bounded, expanded plan.

```text
seed ──► loop ──► generate ──┬──► left  ──┐
           ▲          ▲      └──► right ──┴──► join ──► decide ──► publish
           │       context                                │
           └──────────────────── again ───────────────────┘
```

Both reviews can run in either order or together. Each must see that
iteration's generation. The join needs both results. The exclusive Decision
forwards the join's original value on the selected arm. The next generator
therefore sees the previous join and the same external context. If no arm
matches, the loop ends without publishing. The model prevents inactive and
blocked steps from starting and omits their separate report entries.

## Two counters

* `max_iterations` includes the first row. An `again` outcome on the last
  row commits a successful Decision and a terminal loop limit error. No
  additional row or publication starts. The active row follows directly
  from the committed decisions.
* `max_steps` limits committed starts per logical node over the entire run.
  Each occurrence has a local attempt count. TLC independently sums those
  counts to check the budget, including failures and interrupted attempts.
  A ready occurrence without credit records a limit error without starting.
  A failed or cancelled occurrence can only be retried with remaining credit.

For example, suppose the first generation fails, then an operator retries
it successfully. With two starts allowed and a request for another round,
the second generator cannot start. The successful repair used its last
credit. A retry never resets either budget.

## Interruption and progress

The model assumes one writer, atomic commits, a fixed plan and an accurate
operator who waits for orphaned processes to stop. A committed intent counts
even if the owner dies before launch. Every outstanding intent becomes
unknown after owner loss. Each needs a validated success or an explicit
failure before resuming any pending work. Resolving an unknown Decision
commits its choice through the same transition as a live return. Completed
choices and payloads remain frozen across resume and selective retry.

A stop cancels ready work and drains workers. A racing success survives.
A crash loses the in-memory stop request. Continuing then requires operator
action. The model bounds exploration to one owner loss and one manual
repair command, which may select one or both failed reviewers. These bounds
apply to the check. They do not constrain operator actions in Weave.

Weak fairness for work assumes a fair scheduler, available storage and
workers that eventually report or time out. Each invocation has finitely
many starts. With no operator assumption, execution eventually settles or
waits for help. With fair reconciliation and resume, it eventually settles
even after a crash. Failure, cancellation and exhaustion are valid terminal
outcomes. No property requires an operator to retry failures.

TLC 2.19 checked safety and immutable successes in all three configurations.

| Check | Iterations | Starts per node | Operator assistance | Distinct states |
|---|---:|---:|---|---:|
| [Single](Single.cfg) | 1 | 2 | Fair | 1,383 |
| [Check](Check.cfg) | 2 | 2 | Fair | 2,299 |
| [Progress](Progress.cfg) | 3 | 3 | Optional | 5,474 |

These finite cases abstract values to producer, iteration and local attempt.
The [ownership model](../ownership/README.md) covers launch and external
effect timing. Neither model can determine whether a failed real command
left a partial effect.

## Negative controls

| Configuration | Expected failure |
|---|---|
| [Stale](Stale.cfg) | Round two joins the first left review with the second right review. |
| [Local](Local.cfg) | Checking only the current occurrence allows a third start after repair. |
| [Refund](Refund.cfg) | Marking an unknown outcome failed incorrectly restores a start credit. |
| [Overflow](Overflow.cfg) | The last `again` opens an extra row. |
| [Replay](Replay.cfg) | Resume erases the committed publish choice before its consumer starts. |
| [Unknown](Unknown.cfg) | Resume makes an unresolved intent eligible again. |
| [Abandoned](Abandoned.cfg) | Without operator fairness, a paused run can wait forever. |

## Comparing Rust with TLC

The 18 rows cover three choices at each reachable iteration for each cap.
The six tab-separated fields are the iteration limit, Decision iteration,
selected arm, next step or terminal outcome, target iteration and payload
source iteration. For instance, `2 1 again loop 2 1` means that the second
loop header receives the first join. The two terminal outcomes use zero for
both iteration fields. The projection deduplicates live and reconciled paths
and omits manual repair. The full model checks attempts and their provenance.

## Closing a round with an excluded consumer

[Barrier.tla](Barrier.tla) refines the ordering at a conditional Join.
One selected arm finishes. The other arm excludes a consumer whose
upstream producer can still execute. Its producer waits on an independent
delay. The Join can finish before that delay. If the closing Decision can
already choose feedback, the second occurrence can win the only start
credit. The Raced control demonstrates this order with two rounds and one
credit. It violates EarlierStartWins even though the total budget holds.

The closing Decision now requires each primitive of this round to have
succeeded or skipped, including package members. A failure, cancellation
or exhausted step prevents closure. Skipping an input at a Join still does
not turn that input into a value. Within the round work can proceed
concurrently. An unrelated branch outside the loop has no such barrier.

TLC checked two rounds with budget 1 (14 states) and 2 (19 states). The
producer may succeed or fail. The Join and producer may finish in either
order. Round one requests feedback, round two requests exit. The safety
checks rule out overtaking, overspending and an exit after a producer
failure. Eventual settlement assumes weak fairness of the finite
advancing actions. Delay, dispatch and completion are abstracted as
eventually schedulable. Crashes and repair are covered separately by
Iteration. The Rust regression holds the first delay on a real socket,
observes a durable Join and verifies the permitted start, absence of
premature publication and a correctly blocked close on failure.

## Entering a package at the end of a counted loop

[PackageEnd.tla](PackageEnd.tla) splits the closing card into setup and
publication. A skipped branch can let its Join return before a delayed
producer finishes. Waiting only at publication lets setup change the outside
world even if that producer then fails. The Premature configuration exposes
this trace. With the entry guard, TLC checked 21 distinct states over two
passes. The package can start only after its predecessors have succeeded or
skipped. Its output also waits for the package's own steps. The CLI regression
in [repeat_cli.rs](../../tests/repeat_cli.rs) holds a real producer open,
then fails and repairs it while checking which package steps have started.
