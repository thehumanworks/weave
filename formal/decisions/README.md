# Holding a key or a button across a decision

## Acceptance and failure cases

* Hold **Grant** over a reviewed proposal. Paste up to 4 MiB of bytes
  ending in Enter and **y**, then release. Approval must remain pending.
  Repeat with one extra byte. Reject the whole paste and cancel the
  press. Splitting the terminator across reads must preserve this result.
* Do the same over **Apply** in Save a copy. A normal paste can change
  the destination. An oversized paste must leave it alone. Neither
  release may publish a file. A fresh tap must still dispatch the action.
* At Unsaved edits, hold **s** through Save and continue, or **d** through
  Discard and continue. The first decision may save the original or
  discard its edits. Repeats must never save the newly opened workflow
  or delete a card. A failed decision must not retry automatically.
  Idle redraws, stray releases and resizes cannot unlock a held key.
  A different accepted key or pointer press permits another decision.

The failure cases include dropping an oversized paste without telling the
editor and forgetting the key that opened a different workflow. The first
leaves a held button armed. The second lets the next repeated key reach
the new board.

## Checks and bounds

Run `nix develop -c ./formal/decisions/check --traces`. The normal check
omits the traces. [Decisions.tla](Decisions.tla) starts at one of the
two buttons or the file switch prompt. The operator's latest gesture
(`last`) is distinct from the editor's captured button or key (`held`).
A completed paste, including a rejected one, ends the gesture. A different
key or a new press also suffices. This stream has no key release event.

* `Safe` checks for stale release, lost tap, repeated switch, unintended
  Save or Delete, a blocked fresh shortcut, leaked paste bytes, a lost
  delimiter prefix and rejection at the exact limit.
* `Progress` allows arbitrary initial inputs. Eventually assume the
  terminal delivers the rest of the terminator and the operator retries
  without further interruptions. A retry releases a valid press or
  starts a fresh tap. On the file screens it uses another input if necessary,
  then **s** or **d**. These steps are weakly fair and the deliberate
  switch succeeds. The model must reach dispatch. There is no time bound.
* [oracle.py](oracle.py) enumerates the input choices on each screen,
  matching the marker by the longest surviving byte suffix. It compares
  all 5,581 labelled edges across 701 states with TLC, including self
  loops and excluding terminal stuttering. It also constructs a fresh
  tap or deliberate key sequence from every unfinished state.
* Thirteen variants must violate the predicted safety check. They drop
  normal cancellation or oversized paste events, split or leak payload,
  reject the exact limit, forget a successful or failed decision, forget
  on a repeat or resize, block a fresh key or drop a tap. A fourteenth
  ignores the final **~**. TLC must report a temporal loop with a full
  buffer and a five-byte partial match.

A frame begins after the opener and an inert prefix of 4 MiB minus six
bytes. This represents the ordinary case and explores each length near
the threshold. Subsequent bytes range over the six terminator bytes and
**y** for every other byte. Each read boundary can occur at any point,
including inside a false prefix. The retained length saturates at
4 MiB plus seven bytes. A longer paste still needs its first complete
terminator. Repeats and additional pastes can cycle without a history cap.

One switch can succeed. Failures conservatively leave the prompt
available for another attempt. A blank press or neutral key represents
an input that keeps the same page. After the switch, a resize leaves the
board usable. The run ends at the first dispatch of Grant, Copy, Save
or Delete. The model omits hit testing, path edits, publication, I/O
and terminal delivery faults. It assumes one ordered stream and one
pointer. It does not prove Rust equivalence or infer physical intent.

The production boundaries are [paste decoding](../../src/terminal/input.rs),
[key suppression](../../src/ui/repeat.rs), [dispatch](../../src/ui/mod.rs),
[board shortcuts](../../src/ui/edit.rs) and [switching files](../../src/ui/browser.rs). The
[PTY cases](../../tests/decision_input.py) separately check the actual
ticket, destination and workflow bytes, including file replacement with
identical contents.
