# A tap followed by a resize

## Acceptance and failure cases

Begin a tap on Apply while editing a command. The second gesture can arrive
after the terminal has already redrawn. A repeated tap must not start a run
or publish the draft. These examples use zero-based columns and rows.

| Layout | Resize | Apply before resize | Same point on the board after resize |
| --- | --- | --- | --- |
| Flow | 48×20 → 22×20 | (18, 18) | Run |
| Flow | 80×20 → 38×20 | (29, 18) | Save |
| Canvas | 124×35 → 48×35 | (46, 33) | Run |

* Release one cell away, still on Apply. Protect both the original press
  and the release when the screen changes.
* Resize before releasing. Drop the capture. A queued release cannot
  commit the pending edit. A later tap at the old press cannot copy it.
* Try a second resize back to the original width. Repeat the same tap
  several times. Interleave drag, stray releases, wheel events and idle
  redraws. None counts as selecting a fresh target.
* Tap a different cell of the desired button. It must still work. Move to
  the other row in the same column, or one column over in the same row.
  A deliberate shortcut can also dispatch the intended action. A key
  or paste cancels a held press and clears the positional restriction.

Forgetting the prior point after Apply is the original failing behavior.
Remembering only the release, only the press or only one subsequent tap
leaves a related gap. Blocking the entire button can leave a phone user
with no usable target.

## Model and oracle

`Reflow.tla` starts just after a press on Apply in a valid command editor.
The board is nonempty, idle and ready to run. Each of the three layouts
has two widths, two columns at the indicated point and both rows of the
footer. Point 1 is the top left cell of this patch. Points 2, 3 and 4
are the right, lower and diagonal neighbors. Run, Save, Copy, Add and
Wire end the trace at dispatch. Apply moves from the editor to the board.

* `Advance` models `LastInput::Press` in [repeat.rs](../../src/ui/repeat.rs)
  and the active button capture in [mod.rs](../../src/ui/mod.rs).
  A missing finish represents a release coordinate still equal to the
  initial press. Resizing cancels any capture and guards the two endpoints.
  Only a new accepted press or usable keyboard or paste input clears them.
* `Monitor` tracks the last gesture as a set and grants a single ticket
  for a release within the same button. `Safe` rejects dispatch without a
  ticket, losing a valid release, and suppressing a deliberate shortcut.
  Leaving the button cancels capture, as do scrolling and mouse zoom.
  Hover and dragging within the button have no effect. The 16 event labels
  include an arbitrary number of resizes and stray releases. There is no
  timeout. Ignored input while too small for editing is stuttering.
* `Released` assumes weak fairness for `Lift`. When a capture persists,
  a release is eventually delivered or another input cancels the capture.
  Safety needs no fairness. A user can choose to wait indefinitely before
  making a fresh selection.
* [oracle.py](oracle.py) paints whole rows from the button lists and
  spacing in [view.rs](../../src/ui/view.rs). It counts overlaps across
  all distinct ordered width pairs from 22 to 180 in each mode at a fixed
  usable height, including both footer rows. Each Run and Save target
  still has a free cell even when two are guarded. It checks the four
  representative cells in each model layout, then independently explores
  the press paths, comparing every labelled edge with TLC's output.

The model abstracts one pointer, ordered events and observed resizes.
It cannot identify missed resizes, predict the user's intent, prove all
other layouts or validate renderer, file and process behavior.
[tests/reflow_taps.py](../../tests/reflow_taps.py) exercises the editor
under a PTY with both renderers and checks saved bytes and actual launches.

## Checks

Run `nix develop -c ./formal/reflow/check --traces`. TLC explores 450
states. The oracle agrees on 4,800 distinct labelled transitions.
The runner requires the predicted invariant failure and final dispatch
for each intentionally broken guard.

| Fault | Predicted failure |
| --- | --- |
| flow, canvas, save | A repeated tap dispatches Run or Save after Apply |
| held, boardHeld | Dropping the pending point permits Copy in the field or Run on the board |
| restore, capture | Returning to the original width permits an unintended Apply |
| start, end | One endpoint can still start Run |
| once, drag, wheel, hover, up | A repeat or unrelated input re-enables Copy |
| all, column, row | A valid neighboring selection gets stranded |
| key, paste | Deliberate input leaves the old cell inaccessible |
| shortcut | An intentional keyboard action is suppressed |

A final check asks TLC to disprove `NoFreshTap` on the correct model.
The witness moves one row down from a guarded Apply point and runs the
workflow with a new press and release.
