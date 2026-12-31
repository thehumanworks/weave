# Repeated taps on terminal controls

## Acceptance cases

* In a blank 22×9 editor, open Starters and tap Back twice at the same cell. The file must remain unchanged. At 38×20 and 124×35 a repeat of Back in a short menu must leave the journal unchanged too. A full-width Back used to cover Save and Run.
* Place a card, delete a wire or apply a reviewed repair. A repeat at the same cell must never save or start a run. Include a repair whose worker already finished.
* Ask to allow or revoke a local proposal and repeat the tap. It must take a separate tap elsewhere to confirm. Widen the terminal between the two taps and the editor must abandon the question. After a deliberate Grant or Revoke, another tap at the same cell cannot confirm again.
* Start a run and tap its footer slot again. It must show the inspector, even if the worker finished before or during that second tap. Stop has a separate header target. A repeated Stop can only request cancellation while the job remains active.
* With a dirty draft, tap Quit, a file in a browser or Apply for a typed Open or New path twice. Neither tap sequence may choose Save or Discard. The same separation protects a clean live run from Stop and quit, and a stored key from Remove.
* Deliberately choose a disposition and repeat the tap, including after a failed save or switch. A failed Save and quit during a run must leave the run active. A switch must not save or launch the new file. A tap repeated on the key Save receipt must never start the workflow.
* Drag off a button and back, resize during a press, release over Grant after pressing a scroll button, or let the worker finish while holding Stop. Releasing must perform no action. An uninterrupted press and release must still work.

## What the checks cover

Run `nix develop -c ./formal/touch/check`. Add `--traces` to see each expected witness.

`Touch.tla` begins just after a pointer Down. The captured action (`grab`) and action at release must match. `sent` records dispatch, with `-` representing no relevant action. A new Down tests the new screen independently.

The finite screens are 22×9, 32×12, 38×20 and 124×35. Each header and footer target uses every column. Both footer rows have the same hit test. Layouts cover the narrow Flow arrows, the 32-column Place here split, both proposal detail layouts, and all six header Stop cells. An empty Flow graph has the Canvas footer. Proposals, Stop and confirmation menus use the same geometry in both views.

For Quit, file switching and key removal, the model allows any visible slot to initiate a request regardless of current menu ordering. Each half of an initiating row has a representative column. The oracle visits all cells in that row before projecting them. Typed path requests originate in the footer. Decisions use rows 0 and 1 only, with Save on the left, Discard on the right and a single destructive decision always on the right. The model counts Back, scrolling and changing view as harmless for these checks. A deliberate successful quit absorbs subsequent input. A failed Save and quit conservatively leaves the job live, so the right end of row 0 can still dispatch Stop.

`oracle.py` paints entire rows, walks input histories for each cell and compares the exact set of labelled state transitions with TLC, excluding terminal stuttering. The model computes target intervals directly. The two methods catch different errors, including rounding and button count differences. Both abstract noncritical destinations and share the interaction contract. Neither runs Rust.

The corresponding production code is in `src/ui/`. See `view.rs` and `view/confirm.rs` for hit testing, `mod.rs` for mouse and resize, `live.rs` for completion, `edit.rs` for inspection and disarming confirmations, `browser.rs` for switching and `credential.rs` for key receipts.

| Invariant | Faults that must violate it |
| --- | --- |
| Works | Drop an ordinary first release. |
| Cancelled | Retain a cancelled drag or resize, dispatch the release target after retargeting or completion. |
| NoFallthrough | Restore a full-width Back or move Place, Delete wire or Apply to the right. |
| Separate | Overlap Allow or Revoke with confirmation, or keep a question armed while widening from 22 to 38. |
| Disarmed | Leave the same confirmation armed after a decision. |
| NoDisposition | Put decisions back in menu rows or over the path Apply footer. |
| NoRepeat | Put Save and quit over live Stop, keep a failed decision armed or return a successful key save directly to the canvas. |
| NoRun | Reuse the Run target after a fast completion or key save. |
| NoRestart | Replace Run with Stop while active or Run on completion, share Stop with Run, or deliver a stale Stop after completion during a repeat. |
| Rearmed | Leave View in the footer after inspecting the finished result and going Back. |

The checker requires TLC's invariant violation exit code and the predicted invariant name for each mutation. Targeted controls also require the exact final dispatch. A key receipt falling through to Save is a valid failure of `NoRepeat`, but it cannot satisfy the separate `NoRun` control. Likewise the old menu layout must demonstrate both Discard and quit and Discard and open.

`Forever` deliberately fails on the correct model. After completion, opening Inspect and returning to the canvas permits a new Run at the original location. This demonstrates why the protection ends at an intervening command.

## Limits

The safety claim covers a single same-cell repeat at fixed dimensions without an intervening command. Each trace includes at most one perturbation, with widening an explicit extra case for proposal questions. The model assumes the first launch succeeds, a result can be inspected and a key entry passes local validation before attempting storage. It includes both success and error destinations for fallible decisions. A ready canvas conservatively exposes Save and Run after repair. `Settles` assumes weak fairness of the next input step, including releases, the repeat and leaving an explicitly opened inspector. It makes no worker completion assumption.

These checks stop at UI dispatch. They exclude additional pointers, third taps, changing dimensions between unrelated taps, keyboard commands, terminal delivery faults, filesystem failures, ticket resolution, worker effects and journal durability. PTY and Rust checks exercise the implementation separately.
