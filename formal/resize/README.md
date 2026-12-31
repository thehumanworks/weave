# Resize while deciding

## Acceptance and failure cases

* At 22×20 open Delete from the file menu at cell (7,12), counting from zero. Shrink to 22×14 and repeat the tap. The file must survive. The old layout put Delete under that tap.
* At 22×20 request Fresh run at (9,8), shrink to 22×10 and tap again. The old layout launched the worker. No new run should appear.
* Narrow a 38-column Save or Discard prompt to 22 columns. Cell (12,0) used to change from Save to Discard. Test the reverse resize too. Repeat on a desktop and with a prompt containing only Stop and quit or Remove key.
* Resize with a button held, during a second Review press, and after returning to the original size. Releasing or repeating a stale gesture, pasting while held, pressing Enter or using a confirmation shortcut while paused must never authorize work.
* Resume with a separate Review tap or the a key. The original decision must reappear with safe menu focus. A repeated tap on that same Review cell cannot choose it. A deliberate confirmation can proceed only under the existing checks. Change the protected document or invalidate local preflight before use and it must still refuse.

## Model and oracle

Run `nix develop -c ./formal/resize/check`. Use `--traces` for the expected counterexamples. The model begins immediately after opening the original prompt. It treats the touch that opened Delete or Fresh run as complete. In a draft prompt the old coordinates describe a choice seen before the resize. No previous disposition has executed.

`Resize.tla` checks all interleavings until the first decision, local refusal or Back. The seven prompts are Delete, Fresh run, three draft switches (narrowing, widening and desktop), Stop and quit, and Remove key. Each permits up to two cell-size changes, including a return to the original dimensions. One environment change may invalidate the document comparison for Save or Delete, or the local Fresh preflight. Explicit Discard does not require the old file to be unchanged.

* The editor must pause on every resize, clear any capture and restore safe keyboard focus. Paused input accepts Back, a separate Review tap or the a key. Enter, y, s and d cannot authorize a decision in this state.
* Rechecking retains the original decision. It cannot silently adopt a newer revision. A change even after rearming or during a held Apply must be detected by the applicable use-time check.
* Each new Down cancels the previous capture. Releases without a matching captured action are inert. Keyboard input and bracketed paste also cancel a held gesture. A second resize while holding Review must leave the decision paused.
* A repeat of Review must be harmless after its button disappears. The button occupies the centered portion of rows 2 and 3. The armed menu has its choices in rows 0 and 1. The armed review has its decision in the footer.

`oracle.py` paints complete rows independently, compares every cell with TLC and enumerates the labelled graph from the seven starting states. Pointer histories use representative cells for the old target, Back, the two menu halves, the Apply footer and the center of Review. They include consecutive Downs, repeated releases, keyboard selection of the last menu entry and the supported shortcuts. The layout comparison includes both button rows, edges and inactive areas. Harmless scrolling and unused cells share a label.

The Rust boundaries are `Editor::resized`, `event` and `mouse` in `src/ui/mod.rs`, `View::button_at` in `src/ui/view.rs`, `recheck_button` in `src/ui/view/confirm.rs`, and `Action::Recheck` handling in `src/ui/edit.rs`. The script runs TLC and Python. The separate Rust test `resuming_a_resized_review_never_confirms_the_original_choice` in `src/ui/tests/touch.rs` exercises production hit testing at widths 22 through 180.

## Controls and limits

The checker requires TLC exit code 12 and the named invariant for each broken variant. For the five original-coordinate controls it also requires the precise outcome. At (7,12) it must be Delete, at (9,8) Fresh run, at (12,0) Discard or Save depending on the direction, and at (30,1) Discard when narrowing the desktop from 124 to 38 columns. Other controls retain held input, skip a second pause, allow paused shortcuts, preserve dangerous keyboard focus, overlap Review with a choice, replace the snapshot, or skip local refusal. The deliberately false `Forever` property must fail on the correct model. Resizing, pressing a and deliberately pressing y can start a fresh run when all checks still pass.

`Settles` assumes weak fairness of the operator choosing Review while paused and a valid confirmation shortcut while armed. It makes no promise that an idle user eventually acts. The environment can invalidate local use once and change size at most twice. Histories stop at the first local outcome even when production can retry a refused preflight. These checks exclude terminal delivery and drawing, arbitrary pixel-only changes, actual I/O, launch ownership, journal revisions, persistence and task effects. The [review model](../review/README.md) addresses recovery evidence separately.
