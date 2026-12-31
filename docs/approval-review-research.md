# Reviewing an agent's proposal over SSH

Reviewed 2026-12-31. Start with a copy of [the offline report](../examples/triggers.json). An agent proposes moving `weekday` from 07:15 to 08:45 UTC and clearing its event binding. The operator wants to check both changes on a phone, allow one save from the MCP client and leave the schedule inactive. A request to run the report is a separate decision.

## What the operator needs to distinguish

- [Codex App Server](https://learn.chatgpt.com/docs/app-server#approvals) distinguishes a file change from a command and reports a request's resolution separately from the item's final outcome. Its [terminal approval queue](https://github.com/openai/codex/blob/main/codex-rs/tui/src/bottom_pane/approval_overlay.rs#L162-L245) matches the thread and request when clearing a file approval. For Weave, label the action before the identifier. Keep the full identity and reviewed content through selection and confirmation. If a proposal disappears, return to the list without transferring the decision to the next row.
- [VS Code tool prompts](https://code.visualstudio.com/docs/agents/run/tools?select-tools-by-harness=copilot-harness) let an operator check a specific destination and allow a single call. [Reviewing the resulting edit](https://code.visualstudio.com/docs/agents/run/review-code-edits#require-approval-before-sensitive-edits) is a separate step. In Weave, granting one edit lets the client request a save. The terminal should say what was authorized and how to revoke it. Reopen the file to inspect the result after that request.
- [GitHub protected branches](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches/about-protected-branches#require-pull-request-reviews-before-merging) can dismiss approvals after the reviewed diff changes. Weave uses exact saved bytes, including whitespace. A pending proposal can match again if someone restores its original base before the grant is spent. Offer revocation even when an edit is stale. Keep unsaved work in the editor and require a fresh review after reconciling a changed file.
- The [MCP tools contract](https://modelcontextprotocol.io/specification/2026-07-28/server/tools#user-interaction-model) recommends a visible choice to deny calls. In Weave, leaving a preview alone preserves the pending proposal. Revocation withdraws it. Neither gesture can stop an operation that has already claimed its grant.

## What fit on screen

I submitted the edit over real stdio with the [independent test client](../tests/mcp_edit.py) and opened the saved report in six PTYs before the editor had a proposal list. I used a disposable directory, empty task PATH and fresh state. The [text driver](../tests/acceptance.py) and [Kitty responder](../tests/graphics.py) showed the same menu capacity.

| View | Workflow entries visible | How to reach a third entry by touch | Existing review area |
| --- | ---: | --- | --- |
| Flow 22×9 | 2 | Menu → Next → third entry | 20×5 |
| Flow 38×20 | 7 | Menu → third entry | 34×15 |
| Canvas 124×35 | 15 | Menu → third entry | 120×30 |

On 22×9 the first two entries were Runs and Triggers. **Next** put row three at the top. No pending proposal appeared in the editor. The subsequent apply attempt failed, the saved bytes matched the original and no run database appeared.

I also ran the read-only `weave approve ID` command in PTYs with `report.json` in a 41-character directory path. It printed 24, 16 and 13 rows respectively. On the smallest screen the final view contained the new time, the count and the safety notices. The old time and both sides of the binding change had scrolled away. On the other screens both sides were visible. Copying the CLI layout into the editor's [reading area](../src/ui/view.rs) would spend at least 13 of the phone's 20-cell rows before naming the affected trigger. Lead with the change and keep the full path, ID and digests reachable.

Typing `weave approve ID` and `weave approve ID --yes` with a 32-character ID takes 100 keystrokes including both Returns. Recalling the first command with Up brings the count to 55. These are character counts with a shell in the right directory. Clipboard, completion and editing gestures vary by device. A third entry would preserve the first two targets, but the [existing Loops regression test](../src/ui/loops.rs) caught it displacing Loops on the first 38×20 page. The Workflow header has room for a dedicated **P Proposals** button on all three sizes.

## Review criteria

Show the saved name, operation and status first. Make the entire before and after comparison reachable by scrolling, including the time, cleared binding and any added commands. Keep task text escaped and separate from the controls. Explain that saving starts no listener and that [an existing listener stops accepting deliveries](triggers.md) when it observes the change.

Use a distinct target for confirmation. At 22 columns, four equal footer controls get 5, 6, 5 and 6 cells. **Allow** or **Revoke** fits in the second slot. Put the one-use limit and action in the confirmation itself. A second tap in the same place that opened confirmation must leave authority unchanged, as should scrolling, resizing and returning with Back.

The comparison used published documentation and source. It involved no live vendor sessions. PTYs approximate terminal geometry and input, leaving real touch accuracy, font width, assistive technology and SSH latency for field testing. The [trigger edit measurements](trigger-edit-research.md) cover the separate CLI scrollback problem.

## What changed in the editor

With one pending change, **P**, **Enter** opens the review. **a**, **y** grants one use after reading. By touch the same path takes five taps at 22×9, 38×20 and 124×35, plus scrolling. The first narrow version split “Pending” after the first letter. The final two-line row gives the action and short ticket ID one line, then the status and change count, job limits or start of the saved run ID. A confirmed decision remains visible if another record prevents list refresh.

The [PTY checks](../tests/approval_ui.py) compare both screen renderers and exercise a dirty draft, stale file and concurrent revoke. The [races](../tests/approval_races.py) include a file change during lock wait, a case-only rename, repeated taps, resize and failed refresh. A [restored-history test](../tests/approval_history.py) uses two histories with identical revision and step statuses. The old grant request fails. A fresh approval runs the failed branch with the restored retained value exactly once in that test.
