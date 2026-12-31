# Saved evidence in the terminal editor

## Acceptance and refusal

Open a stopped run, inspect a failed step, preview a selective retry and
choose Apply. The work and retained values must come from the run inspected.
Repeat with a different valid journal restored under the same run ID and
revision, first before preview, then after preview. The next gate must refuse
the stale decision without a journal mutation or launch. Try a newer owner
commit in each window too. Repeat for a forward or undo outcome, including
the interval between Apply and typed confirmation. Recording an outcome
starts no child.

Cancel the review or type the wrong confirmation. No work may start. Apply
twice to the same review. Only one decision may reach the worker, even for
a fresh run that leaves its source revision unchanged. A job stop *after*
dispatch can still race a commit.

Restore the entire stopped journal to the authentic pre-operation image.
Another editor with its own explicit approval for that image can act again.
The journal cannot distinguish this from its first use.

## What the check covers

Run `nix develop -c ./formal/review/check` or add `--traces`. TLC 2.19 found
737 distinct states. [The oracle](oracle.py) crosses the prefixes of each
operator interaction with every one-field replacement of a saved row. It
matches all 1,735 non-idle source, event and destination triples from
[ReviewEvidence.tla](ReviewEvidence.tla). No fixture needs regeneration.

* Fix one run ID, one target and one operation per trace. The six operations
  are retry, resume, rollback, fresh, forward resolution and undo resolution.
  Resolution requires Apply and a valid typed decision. Invalid input leaves
  the dialog open or the operator cancels.
* Compare the result loaded into [Live](../../src/ui/live.rs) with the
  evidence used for [review](../../src/ui/runs.rs) and again with the
  [owner's read](../../src/recovery/journal.rs). The eight images are the
  original, a newer revision and six different same-revision records.
  Changes stand for a header, workflow instruction, input binding, retained
  success, forward state or undo state. Compare the saved workflow and actual
  records before preparing the operation or filling in display-only steps.
* Eligibility can lapse independently of evidence. It represents the
  applicable directory, action and preflight checks. Unknown effects block
  execution. A resolution requires an eligible uncertain outcome or a
  verified failed undo. An unavailable lock or a failed check can refuse
  work before the first mutation.
* Count at most two decisions that reach their first durable change. In-place
  changes advance the source revision. Fresh creates another run. After the
  first change, try one extra Apply on the consumed decision or one peer
  with its own explicit approval of the original evidence. A restore can
  erase a revision change while the model still counts both decisions.

Weak fairness of `Progress` assumes the operator eventually acts or cancels
and the worker eventually commits or refuses. Repeated storage changes
cannot postpone that choice forever. The model assumes consistent reads,
exclusive ownership until commit, cooperative clients and reliable evidence
comparison. It does not verify serialization, the filesystem, actual key
handling, media bytes, child processes or truthful operator decisions.
Storage replacement is allowed only between accesses. See the
[ownership model](../ownership/) for crashes and unknown effects.
There is no exactly-once guarantee for external work.

## Expected counterexamples

| Control | Witness |
|---|---|
| `preview`, `claim` | A revision-only check accepts a different image at preview or under the owner lock. |
| `revision`, `permit`, `unlock` | Ignore an intervening commit or lost eligibility, or allow replacement after the owner check. |
| `automatic`, `untyped` | Dispatch without Apply or skip typed confirmation of an outcome. |
| `repeat` | Deliver Apply twice on a fresh decision. The source revision still matches. |
| `peer` | Another editor reuses its stale decision after an in-place change. |
| `restore` | On the correct model, retry commits, authentic storage is restored, and another approved retry commits. This refutes a stronger claim across total rollback. |
