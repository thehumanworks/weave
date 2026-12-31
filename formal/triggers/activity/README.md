# Reading trigger Activity

## Acceptance cases

* An older **inbox** run resumes while **daily** is still the newest
  trigger run. With room for only one recent result, show both the
  blocking inbox and the daily result. A replay counts as a trigger run.
  A manual run and three unrelated trigger runs all sort ahead of them.
  Each unrelated run differs in exactly one of source, working directory
  or directory identity.
* A webhook or schedule can lose its owner between the journal scan
  and the lock check. A forward or rollback interruption still blocks
  the source. Recheck the committed revision before reporting owner
  loss. If a writer already finished, require a fresh read.
* Show a daily run, then admit a new daily run. Opening the displayed row
  must still select its **full run ID**. If that run was forgotten, lost
  its owner, or advanced one revision without changing status, refuse.
  A similar prefix, newer event or other trigger may never take its place.
* A successful read makes no claim about whether a listener is armed.
  It never changes the journal. An empty report reaches the same
  conclusions about a listener as a report with a running job.

## What a read observes

[Activity.tla](Activity.tla) follows [RunScope::activity and
open_activity](../../../src/recovery/activity.rs). A single SQLite
snapshot supplies both the newest trigger results and the independent
[admission query](../../../src/recovery/delivery.rs). Release this
snapshot before trying the nonblocking owner lock. If a running row
has no live owner, only an unchanged header permits the projected
interruption. An occupied row shown twice must have the same projection
in both places.

A lock held when probed leaves the initial SQL header as sampled.
Completion, lock loss or a new admission can race display. A fresh
scoped lookup at selection checks the displayed ID and revision,
including the owner-loss bit. A changed workspace fails this lookup.
The read ends before any recovery decision. A successful inspection
does not grant authority to retry, resolve or launch.

## Bounds and assumptions

The model uses three local trigger runs across two trigger IDs and
four static distractors. Its page holds one result to exercise the
production limit of ten on smaller histories. Digits after status
letters represent revisions. Even numbers represent committed rows
and odd numbers represent projected interruptions. The old failed
run can be retried or rolled back, lose its owner, or finish. It can
also advance while its running label stays unchanged. Both forward
and rollback interruptions can be committed. The newer replay may be
forgotten, and one last trigger run may arrive. Only one local trigger
run can occupy the scope, as checked in the [repair
model](../README-repair.md).

One read includes a scan, an owner check and at most one selection.
An empty page ends immediately. `Settles` assumes weak fairness of
the reader, including an eventual choice on a nonempty page. Local
operations must return. This check gives no wall-clock bound.

We assume correct SQLite reads, immutable run IDs and origins, reliable
owner locks and an intact journal. Labels stand for the stored fields.
The model omits malformed data, lock-file replacement, arbitrary
restores, rendering, external effects and listener transport. The
counterexample to `AlwaysFresh` on the correct model is intentional.
A worker can finish while its earlier running label is visible.

## Reproduction

Run `nix develop -c ./formal/triggers/activity/check`. Append `--traces`
to see the counterexamples. `--update` performs the same checks and
writes no fixtures. TLC 2.19 generated 6,207 states, 3,008 distinct.
An independent [Python oracle](oracle.py) interleaves complete per-run
histories. It uses in-memory SQLite with 16-digit IDs and separate
origin records, evaluates workspace filtering and compares all 4,375
distinct labelled non-idle transitions with TLC.

| Broken variant | Required witness |
| --- | --- |
| source, cwd, identity, manual, receipt | A foreign or manual row enters the page, or a replay disappears. |
| slice, route, rollback, stored | The occupied row is hidden by the page limit, trigger ID, rollback or saved interruption. |
| lock, blind, split | A lost owner, a concurrent finish or two copies of the same row yield inconsistent status. |
| write, armed | Publishing activity changes the journal or claims a listener is active. |
| position, prefix, gone | Opening redirects a selection or resurrects a forgotten row. |
| revision, abandoned, workspace | Inspection accepts a new revision, lost owner or changed workspace. |
| evict | A newer delivery prevents inspecting an unchanged older row. |
