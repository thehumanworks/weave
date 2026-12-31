# Starting a foreground session on a narrow terminal

Reviewed 2026-12-31. The task is to check one saved report, allow one run of **weekday** or **inbox**, and keep the terminal open to observe it. [The operator guide](triggers.md) covers the commands supported by the current build.

## What disappears before approval

I copied [the event report](../examples/triggers.json) to `report.json` in a disposable directory with a new `WEAVE_STATE_DIR`. I ran `weave listen report.json weekday --max-runs 1` and repeated it for `inbox`. These were real preview processes before interactive confirmation. I counted wrapped lines in a local macOS PTY with pyte, excluding the trailing empty row. The absolute workflow, workspace and state paths were 35, 23 and 29 ASCII characters.

| Terminal | Schedule lines | Webhook lines | What remains visible at the bottom |
| --- | ---: | ---: | --- |
| 22×9 | 33 | 35 | Instructions and the approval spread over four rows. The trigger and limits are gone. |
| 38×20 | 22 | 22 | Workspace and limits. The trigger name and file have scrolled away. |
| 124×35 | 15 | 14 | The entire preview, with room for a prompt. |

The six previews left the file intact and created no state directory. A public marker on piped webhook stdin remained unread. With shell history, repeating the command still requires appending 75 characters including the space, `--approve ` and the 64-digit value. Copy and paste may shorten that interaction when the terminal and SSH client permit it.

## Choosing a confirmation path

| Approach | Finding and decision |
| --- | --- |
| Separate preview and digest | Works without a terminal. Keep this interface for launchers, JSON consumers and operators moving between terminals. |
| Review and confirm in one process | [Terraform apply](https://developer.hashicorp.com/terraform/cli/commands/apply) normally asks before applying a generated plan. Disabling input without a separate approval can fail closed. Offer an explicit interactive mode. Leave ordinary preview inert. |
| Read the answer from stdin | [Docker login](https://docs.docker.com/reference/cli/docker/login/) accepts a secret on stdin to keep it out of command history. Weave already reserves that stream for the webhook bearer. Read the operator's decision from the [controlling terminal](https://man7.org/linux/man-pages/man4/tty.4.html) and check its [foreground process group](https://man7.org/linux/man-pages/man3/tcgetpgrp.3.html). |

Keep the complete, escaped review available. Repeat the trigger and source, next time or route, limits, effects and retention near the question. Make the final decision legible in seven rows for the sample. A short fresh challenge is a useful guard against pasted commands and queued replies. The full approval value must still bind all settings and the original snapshot. A short answer is public and provides no identity guarantee.

Accept one bounded line within a finite deadline. Refuse a detached or background prompt, an empty or wrong answer, EOF, interruption and expiry. Recheck the selection after the wait and before admitting work. Rejecting the prompt leaves the bearer and journal untouched. Once an answer has been accepted, cancellation can race a subsequent read or journal creation. On [OpenSSH](https://man.openbsd.org/ssh.1), request a PTY for the interactive shell and pipe the bearer **inside that remote shell**. Keep using the digest path when no PTY is available.

## Feasibility and limits

I tested a disposable prompt sketch on all three PTY sizes. It displayed a seven-row webhook summary and read a line from foreground `/dev/tty` while stdin held a public marker. An exact answer succeeded. A wrong code, an extra character, blank line, Ctrl+D, expiry and a background process group each failed. All 21 trials left the marker unread. A separate detached process could not open the terminal. The prototype used a fixed test code and sent no webhook. These measurements establish local terminal behavior. They leave actual SSH latency, phone keyboards and listener admission to separate tests.


## Implementation evidence · 2026-12-31

An independent probe on macOS found that [poll](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/poll.2.html) could report an invalid descriptor on the open `/dev/tty` alias even when foreground checks and reads worked. [Darwin select](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/select.2.html) worked on the same descriptor. Weave now uses short waits on this one local descriptor, checks the descriptor against [the set size limit](https://man7.org/linux/man-pages/man2/select.2.html) and refuses unsupported descriptors. When a terminal does not supply carriage returns, the prompt writes them itself. Two 22×9 tests reproduced the split confirmation line with OPOST or ONLCR disabled before this change.

The built binary takes an exact six-digit line on the foreground terminal. After an inert preview, repeating the previous command needs ten characters including the space for ` --confirm`, followed by the six digits and Enter. A withheld answer expired after 120.105 s without consuming the marker or creating state. The seven summary lines and the answer line fit a 22×9 PTY. Longer names have an ellipsis in the reminder and a full escaped rendering above it. See [prompt cases](../tests/trigger_confirm.py), [input and cancellation waits](../tests/trigger_wait.py) and [the startup model](../formal/triggers/consent/README.md).

An independent reviewer held the journal lock across a minute boundary. The listener advertised one time and immediately admitted the previous minute. A repeat at 03:56 UTC recorded the wrong minute in the output and journal. The clock now starts after the journal check. Its own high-water mark determines the three advertised dates. After a lock spanned 03:58 UTC, the fixed binary advertised 03:59 UTC and wrote one report for exactly that minute. Repeat on a quiet host with `nix develop -c python3 -B tests/trigger_clock.py --weave target/debug/weave`. Allow two minute boundaries. The normal suite uses a deterministic [clock model](../formal/triggers/README-clock.md) and Rust tests.

The terminal can be controlled by a local process. Only complete pending lines are visible in canonical mode. A later keystroke may arrive after the final check. The short public answer can repeat by chance. It is an interaction guard, with authority limited to this in-memory selection. Neither the PTY tests nor the model establish trusted human identity, guarantee wakeup times or prove external effects.
