# Reverse compensation

Run `nix develop -c ./formal/compensation/check` from the repository root.
Add `--traces` to see the three expected counterexamples. Use `--update`
after an intentional model change and review the fixture diff.

[Compensation.tla](Compensation.tla) checks a diamond in compiled order
`a b c d`. Both `b` and `c` depend on `a`, and `d` needs both. Forward work
can fail, be retried or lose its result. Rollback starts only when no
forward step is ready, running or unresolved. It permanently freezes the
run, even if there are no hooks.

One worker visits confirmed successes in reverse plan order, skipping
steps without hooks. It saves an intent before each call. A recorded
failure stops the worker. A crash can leave an intent either before or
after the effect. An operator must reconcile that intent against the
outside world and record success or failure. Another rollback invocation
retries a failure or continues past an acknowledged success.

## What TLC checks

- Safety covers the freeze, eligibility, transitive dependencies, sibling
  order, one active hook, durable acknowledgements and duplicate effects.
- Each invocation eventually stops if the worker gets scheduled and
  active calls return or are interrupted. Completion also needs crashes
  and failures to cease and an operator to keep reconciling and resuming.
- The direct-child mutation lets `a` run before `d` when only those two
  have hooks. Blind replay can repeat an effect after a crash before
  acknowledgement. Removing the operator assumption leaves a failed
  hook waiting forever, even after faults cease.

The model assumes one writer, atomic journal updates and accurate
reconciliation after old processes have stopped. It counts only complete
external successes. A real exit status or operator decision records a
claim. Weave cannot verify external state or rule out partial effects on
failure. Check that retrying is safe or use idempotent hooks.

[orders.tsv](orders.tsv) contains the six reachable success sets crossed
with all 16 hook sets. Each tab-separated row gives successful nodes,
nodes with hooks and the observed acknowledgement order. A dash means
empty. This fixture checks order in Rust. The model separately explores
crashes, recovery and retries on this bounded graph.
