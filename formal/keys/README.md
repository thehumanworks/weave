# Run, stop and a pending edit

## Acceptance cases

* Press **r** on a ready board. Repeat while the worker runs, after the last task reports, after the worker joins and after a shrink and grow. The first repeat opens Inspect. Further repeats in Inspect cannot leave it, stop the job or launch a second one.
* View the job while it runs. Leave before it finishes. A later completion still needs a view. Stay in Inspect through completion and then go Back. The next intentional **r** may run. Moving a card alone must preserve an unread result.
* Edit a command while the worker runs. Try Apply. Press **Ctrl+C** before and after completion. Shrink until the edit is hidden and press **q**. Restore a usable terminal. The same text, cursor and draft must survive. Only an explicit Apply after the worker joins changes the task.
* **Esc** or Back can abandon the field. A clean idle board may quit with **q** even below the minimum size. Stopping cannot exit, save, accept pending input or discard it.

The old Run/Stop toggle could interrupt a running worker or launch again after a quick completion. Stop escaped the current field and a second interrupt could cancel it or leave the editor. A hidden field also looked like a clean board to the old quit check.

## Checks and limits

Run `nix develop -c ./formal/keys/check` or add `--traces`. The model starts on a clean or dirty board with one selected task. One worker can be running, stopping or joined. Histories stop at exit or a second launch. Within that bound keys, resizes, refusals, saves and edits can repeat in any order. Usable screens include Flow and Canvas. A hidden screen accepts Stop and the restricted quit shortcut.

* `Keys.tla` tracks permission for another launch independently from the unread flag. A successful semantic edit, or returning from Inspect after the worker joins, restores permission. Ctrl+C only requests cancellation. The worker might still finish normally. “cancelled” here records a join following a stop request, irrespective of the actual task outcome.
* `Closed` assumes weak fairness of the first worker joining, even if a quit prompt is open. The operator need never answer that prompt or start again. The deliberately false `NeverAfterReview` must fail with a second launch after viewing a completed run.
* `oracle.py` independently enumerates the controls for each page. The graph covers 246 states and 1,600 transitions over 12 events. Each edge comparison includes the original state, input, dispatched operation and resulting state. The oracle also checks explicit paths through a blocked Apply, cancellation, a hidden field, a subsequent Apply and a deliberate rerun.
* Each of 19 broken variants must fail the safety invariant with the expected reason, input and dispatched operation. They alter run eligibility, Inspect, result visibility, interrupt handling, cursor or text retention, exit, Apply and Save. A different failure or a successful mutation fails the check.

The edit represents a changed command with a cursor between two tokens and at most one additional letter. Further typing stays in that class. A move changes only geometry. Back groups the explicit actions that return from Inspect or cancel a field. The quit prompt abstracts over resize pauses, and leaves its actual decisions to [the resize checks](../resize/README.md).

The production boundaries are `Editor::event` and the poll loop in `src/ui/mod.rs`, `action` and `swap` in `src/ui/edit.rs`, and `Live::show_result` and `poll` in `src/ui/live.rs`. This abstraction omits terminal decoding, hit testing, Unicode editing, task effects and persistence. [The PTY tests](../../tests/keyboard_run.py) separately cover Unicode cursor placement, Stop taps, file bytes, local process counts and the journal.
