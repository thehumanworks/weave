# Reviewing an external edit in a dirty editor

## Acceptance cases

Open a workflow, edit a trigger locally, then let another editor save a new card. Choose **Compare**, **Combine** and **Apply**. Both changes appear in the draft. The workflow file remains byte-for-byte unchanged. Undo restores the trigger edit alone. Redo restores both changes. Only a separate Save publishes them.

* Undo through the combination and try Save. Try again after another Undo, after making a fresh edit or after saving the combination first. The older history must never let Save silently erase the added card. Ordinary edits and Undo on the combined branch must still permit Save.
* Change the file by a single space after Compare or during confirmation, replace its contents with a conflicting edit, remove it or make it unreadable. Change the file selection or local draft, or introduce a live run. The previous review must grant no replacement. After a stale refusal, restoring the original bytes cannot revive Apply. Start a new review.
* Fail the draft update or an early file write. Keep the draft and its undo history. If the final directory sync fails **after** publication, the replacement is already visible. A subsequent save must use that published revision for comparison.
* Save once, edit the combined graph, then fail directory sync on a second save. Undo the edit and quit. Ask about the now-unsaved older draft. After a formatting-only external change, undoing a saved combination may produce exactly the saved graph. The older snapshot still needs a prompt.

## Reproduce

Run `nice -n 12 nix develop -c ./formal/combine/check --traces` from the project root. Omit `--traces` for short results.

## What the model checks

[Combine.tla](Combine.tla) starts with two snapshots in the editor. `O` is the opened graph and `L` adds a local trigger. `D` is the peer’s graph with a new card. `Dw` has identical content and a different final newline. The peer can also publish a conflicting trigger, leave an invalid file or remove it. A pending review may observe a different path, changed draft or active worker. Each of these disturbances is tested separately.

* **Compare and Combine.** Only a disjoint change can reach confirmation. Both Combine and Apply check the selection, draft, worker and exact bytes. A refusal leaves the review inert. Returning the bytes before anyone observes the change is allowed. An observed refusal requires a fresh review.
* **Apply.** A successful Apply adds one snapshot `M` containing both edits, adopts the peer’s bytes for the next save and clears Redo. Nothing is published. A failed Apply leaves Undo and Redo alone.
* **Undo and Redo.** A snapshot belongs to one of two groups. Older snapshots retain the original ancestor `O`. The combined group shares the current document’s expected file bytes. Undoing to the older group blocks Save, Rename and Delete. A new edit in that group inherits the restriction. Comparing again on `L` uses `O`. Otherwise the missing peer card could be misinterpreted as a deliberate deletion. Ordinary edits and history navigation within the combined group remain savable.
* **Save.** The file can change while the editor waits for the directory lock. The comparison under the lock decides. A successful rename advances the expected bytes even if the final directory sync fails. A failure before publication cannot advance them. The model checks the actual card contribution independently of the editor’s group identifier.
* **Quit.** The editor compares its normalized draft with the saved graph. The latter must advance with the raw comparison bytes. A snapshot in the older group always requires a prompt. The model observes only the choice between prompt and exit. A separate initial history isolates matching graph bytes across a saved, formatting-only combination and explores Undo, Redo and Quit.

TLC 2.19 generated 20,626 states, including 1,712 distinct states. [The independent enumeration](oracle.py) compares all 20,623 labelled transitions, including refusals and repeated keys. It uses two stacks instead of a timeline and cursor, compares example byte strings directly and derives save eligibility from the draft’s contents. Explicit paths check Undo, Redo, a second Compare using the original ancestor, edits on older snapshots, writer waits and both I/O error outcomes.

The checker requires 25 safety mutations and one progress mutation to fail for the predicted reason. The controls cover six changed selections or inputs at Apply, a conflicting edit, stale Combine, reviving a refused confirmation, early publication, failed edits and writes, losing Undo, stale publication, directory sync, two missed quit prompts, four ways of writing from older history, blocking a valid Save, Rename, Delete, losing the original ancestor and a permanently pending writer. `--update` performs the checks without writing fixtures.

## Bounds and assumptions

The model represents one named file, one independent change on each side and one further edit on the chosen branch. The history holds at most four snapshots. Repeated Undo, Redo, fresh reviews of the same two disjoint changes, file replacements and saves may cycle. A pending Save eventually settles, including refusal, under weak fairness of the writer completing. This assumes cooperating writers, eventual access to the lock and returning filesystem operations. Neither the operator nor another writer must act.

The production boundaries are selection checks in [compare.rs](../../src/ui/compare.rs), history in [edit.rs](../../src/ui/edit.rs), file operations in [browser.rs](../../src/ui/browser.rs) and publication in [document.rs](../../src/document.rs). Group 0 in the model represents the original history, whose snapshots retain their common base in `prior` upon Apply. Group 1 represents the new snapshots without a frozen base. The `expected` value tracks the document's comparison bytes for the next write. The `saved` value tracks the normalized graph used by [Editor::dirty](../../src/ui/mod.rs).

The model assumes the [graph merger](../../src/document/combine.rs) classifies conflicting and disjoint edits correctly. It does not prove that algorithm, memory limits, path alias handling, keyboard or pointer dispatch, repeated combinations of distinct incoming graphs, Save a copy, crash durability or behavior of uncooperative writers.

The Rust tests `a_published_save_with_uncertain_durability_advances_both_bases` and `undo_across_equal_changes_still_requires_a_review` check the dirty flag at these boundaries. `sync_errors_preserve_the_revision_visible_to_other_writers` injects I/O errors before and after publication. [The editor tests](../../tests/draft_review.py) exercise real process pipes, terminal interaction and saved bytes separately.
