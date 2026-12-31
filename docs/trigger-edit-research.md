# Reviewing trigger edits over MCP

Reviewed 2026-12-31. An operator asks an agent to move the weekday report from 07:15 to 08:45 UTC, clear its event binding, remove the old inbox and add a new webhook bound to `event`. The operator wants to confirm which sample each run would use before changing the file.

## What shaped the edit contract

- The [MCP tools contract](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) gives the caller a schema and structured results. It recommends visible user control and input validation. Extend the existing proposal tool with typed operations. Return the old and new definitions together for an update, the full definition for an addition or removal and a repair hint for an invalid edit. Keep approval in the operator's terminal. A successful tool call alone cannot authorize an edit.
- EventBridge Scheduler has separate [create](https://docs.aws.amazon.com/scheduler/latest/APIReference/API_CreateSchedule.html), [update](https://docs.aws.amazon.com/scheduler/latest/APIReference/API_UpdateSchedule.html) and [delete](https://docs.aws.amazon.com/scheduler/latest/APIReference/API_DeleteSchedule.html) operations by name. An update resets omitted optional fields. Reading the current schedule first matters. In Weave, start from the selected file's exact base, replace a trigger by stable ID and reject conflicting instructions for that ID. Omitting `input` in a replacement clears the binding. Show the switch to manual samples explicitly, even when the operator asked only for a time change.
- [n8n separates saving from publishing](https://docs.n8n.io/build/understand-workflows/save-and-publish-workflows#how-publishing-works). A published version drives its production triggers. Weave has a foreground listener tied to the reviewed file. Applying a proposal starts no listener. An existing listener stops taking events when it observes a changed file. A run already admitted keeps its snapshot. Explain these consequences beside the change.

## What fit on a phone

Before adding trigger proposals, an independent stdio client proposed the [phone](../examples/phone.json) to [review](../examples/review.json) change with the helpers in [mcp_edit.py](../tests/mcp_edit.py). I ran `weave approve ID` without `--yes` in three real PTYs and decoded the output with pyte. The temporary working directory name was 28 characters including the path. A subsequent apply was refused, the original bytes were unchanged and no run database appeared.

| PTY | Printed rows | Visible at exit |
| --- | ---: | --- |
| 22×9 | 43 | Only the final wire, file notice and approval instructions |
| 38×20 | 26 | Part of the first prompt, second card, wires and instructions |
| 124×35 | 16 | Complete review |

For the trigger task, I separately simulated two layouts in pyte. The counts below exclude workspace, hashes and approval instructions. Each layout shows four records, including both sides of the time change. The original values come from [triggers.json](../examples/triggers.json).

| Layout | 22 columns | 38 columns | 124 columns |
| --- | ---: | ---: | ---: |
| Compact JSON with a sign per record | 13 | 8 | 4 |
| ID and binding, then time or route on a new line only when needed | 8 | 4 | 4 |

At 22 columns this candidate layout preserves each changed field.

~~~text
− weekday → event
  UTC 15 7 * * 1-5
+ weekday · samples
  UTC 45 8 * * 1-5
− inbox → event
  POST /hooks/inbox
+ ready → event
  POST /hooks/ready
~~~

Keep both sides of an update adjacent. Use the same signs and order on a desktop. Wrap long IDs without abbreviating them. Leave the complete review in scrollback and repeat the action summary near confirmation. A summary cannot substitute for reviewing commands and prompts.

These are pre-change terminal measurements and a layout experiment. I read the external products' documentation without operating live accounts. Real phone scrollback, font widths, client approval prompts and the behavior of agents selecting optional fields still need field testing.

## Integrated terminal measurements

On 2026-12-31 I ran the built `weave approve ID` on a PTY with a weekday edit, a removed route and a new route. The first layout printed 29, 21 and 18 rows at 22, 38 and 124 columns. At 22×9 the count disappeared above the viewport. The revised layout keeps complete IDs and quotes cron fields, and puts the time or route beside the binding when it fits. The 38×20 example fit in 18 rows. At 22×9 the count, inactive status, task status and approval command remained visible. The other changes still require scrollback on a small screen. The absolute directory name affects total length. [The subprocess test](../tests/trigger_author.py) checks visible text and that a preview neither approves nor runs.
