# Repeating Run over SSH

Reviewed 2026-12-31. The task was to start one workflow, see what happened
and stop it if needed. Repeating a key across completion should neither
create another run nor throw away text.

## Before the keyboard change

I used the local Rust 1.89 build from `15dcbe9` plus the pending starter,
touch and resize changes. Run already became View for taps. Each row below
gave the same result in all six PTYs. I used text and simulated Kitty at
22×9 and 38×20 in Flow and 124×35 in Canvas. Every case had a fresh directory
and journal. I counted local shell launches and checked `weave runs --json`.

| Input | Observed in each layout |
| --- | --- |
| **r**, wait for completion, **r** | Two launches and two successes while the toolbar said View. |
| **r**, wait for a FIFO-gated shell to start, **r**, wait for cancellation, **r**, release shell | Two launches. One cancelled run and one success. |
| Repeat both tests after changing size before the second key | Same outcomes. I grew 22×9 to 38×20 and shrank the other sizes to 22×9. |
| **r**, wait for the gated shell, **Ctrl+C** | One launch, cancelled. Another **Ctrl+C** after cancellation exited a clean editor. |
| **r**, finish, **Enter**, **Esc**, **r** | Two deliberate successes. Inspection and Back already work as a way to ask for another run. |

I also used [the closed review replay](../tests/recording.py) in all six
layouts with a separate receipt directory per run. Pressing **r** again
after Claude failed started both reviewers again. Each history showed
Claude failed, Codex succeeded and Pi blocked. Four reviewer launches
instead of two, with no useful new input. No live providers were involved.

**Lost field text** was the more serious failure. Start the
[gated shell](../tests/touch_effects.py), press **e e**, paste a unique
suffix and press **Enter**. The editor asks to stop the run. At 22×9
that instruction ends at “Stop the run before e”. Pressing **Ctrl+C**
cancels the run and closes the field. Reopening it shows the old command.
All six layouts lost the pending suffix.

## How other terminal tools handle the same choice

| Source | Finding and decision |
| --- | --- |
| [mprocs 0.7.3 keymap](https://github.com/pvolok/mprocs/blob/v0.7.3/README.md) | Start, stop and restart have separate keys. Starting a running process is harmless. Keep Stop separate. An immediate restart shortcut carries too much risk for a paid review. |
| [Process Compose TUI](https://f1bonacc1.github.io/process-compose/tui/) | Start, Stop and Restart are separate actions. Its sample keymap uses F7, F9 and Ctrl+R. Full-screen logs help on a narrow screen. Keep a focused inspection view and avoid requiring function keys. |
| [Blink Shell on iOS](https://docs.blink.sh/) and [Kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) | Blink exposes Ctrl and Esc on screen and lets users pinch to resize. Distinct repeat events require terminal support and negotiation. Keep a tappable Stop and defend the transition even when all the editor receives is another plain **r**. |

## Acceptance targets

* **r** starts from Run. From View it opens inspection. Further **r**
  presses there leave the job alone, even across completion or resize.
  Viewing the result and going Back should restore Run. This costs two
  extra keys for an immediate intentional rerun. No delay or timer.
* Keep **Ctrl+C** and the visible Stop action available during work.
  When Apply is blocked, show a hint that fits, such as “^C stop · retry
  Apply”. Keep the pending text and cursor through cancellation and repeated
  interrupts. Require a new Apply. **Esc** explicitly cancels the field.
* Check the launch receipts, saved bytes and journal again after the
  change. Include an interrupt while the terminal is too small to edit.

These tests replayed ordered bytes and terminal size changes. They did not
measure physical key repeat, a phone keyboard, network delay or a particular
SSH client's gesture delivery. The comparisons use the linked upstream
documentation. They make no claim about those tools fitting 22 columns.
