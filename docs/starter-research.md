# Starting a workflow on a phone

Tested 2026-12-31. Begin with `weave edit report.json` in an empty directory. Build and save the [event report](../examples/triggers.json) with a weekday schedule and a webhook sharing one JSON input. In a fresh directory, build the [parallel agent review](../examples/review.json) and save it without running it.

## Actions from an empty editor to a saved file

I compared the binaries immediately before and after Starters in real PTYs with [text](../tests/acceptance.py) and [emulated Kitty](../tests/graphics.py), disposable directories and a new `WEAVE_STATE_DIR` each time. Both renderers gave the same counts. The saved JSON matched the example after omitting card positions.

| View and input | Event report, before → after | Agent review, before → after | First page of Add |
| --- | ---: | ---: | --- |
| Flow 22×9, touch | 75 → 3 | 70 → 3 | Staged diff and Shell |
| Flow 38×20, touch | 50 → 3 | 39 → 3 | Through Outputs |
| Canvas 124×35, touch | 49 → 3 | 35 → 3 | All ten items |
| Keyboard, all three | 49 → 3 | 34 → 3 | Unchanged |

One action means a tap, key chord or paste. Building by hand included **Save**, six pastes for the report or two for the review. I used **Add → Place here**, **Edit** (via **Menu** on the smallest screen), **Menu → Wire input** and **Menu → Triggers**. I chose **Custom UTC**, renamed the schedule, added the webhook and bound each event to the JSON input. These are measured paths. Copying an existing file can be faster for someone who knows where it is.

With **Starters → Event report → Save** or **Starters → Agent review → Save**, there were no pastes. The keyboard equivalents were **S 1 s** and **S 2 s**. Across all 24 combinations the path remained absent until Save and no run journal appeared. [The starter tests](../tests/starters.py) also cover running the offline sample and inspecting what the output received.

## Decisions

- Preserve the first pages of **Add** and **Triggers**. At 22×9 it already takes six taps to place the first JSON input. Use the blank canvas for **S Starters**. Two choices fit on one page. Lead with the offline report.
- [Node-RED's import dialog](https://nodered.org/docs/user-guide/editor/workspace/import-export) offers examples in the current flow or a new flow. [GitHub Actions](https://docs.github.com/en/actions/how-tos/write-workflows/use-workflow-templates) opens a template for editing before commit. Insert the bundled graph as one undoable draft in an empty workflow. Merging into an existing draft would need decisions about names, binding conflicts and layout. Zero visible cards alone cannot establish that a workflow is empty.
- [n8n separates webhook testing from production](https://docs.n8n.io/integrations/builtin/core-nodes/n8n-nodes-base.webhook) and [requires publication for a schedule](https://docs.n8n.io/integrations/builtin/core-nodes/n8n-nodes-base.scheduletrigger). For Weave, a first **Run** of the report can show ticket 42 entirely offline. Neither inserting nor saving should start a listener. Before a review run, warn that agents may send staged code to providers and incur charges.

I also tried repeated taps on short terminals and verified that an existing Unicode file name and local `$schema` survived undo, redo and Save. Tapping **Starters** twice stayed in the chooser. On 22×9 Flow, a second tap on **Agent review** opened the new card's details and dismissed the warning. It neither saved nor ran the workflow. The tests used simulated taps on a local PTY. Actual phone reach, SSH latency and recognition of labels remain unmeasured. The comparisons above use published documentation, without live service access.

## What happened on a second tap

Checked 2026-12-31 with independent PTYs. The [W3C pointer cancellation guidance](https://www.w3.org/WAI/WCAG22/Understanding/pointer-cancellation.html) made us test presses released after leaving the target. Its [modal dialog guidance](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/) informed the initial focus on Back when a draft might be lost. Neither handles two separate valid presses on different controls rendered in the same place.

We considered a time threshold. An SSH client can batch presses or space them across a redraw. Separating the controls lets the same tests cover either timing. These are terminal cell measurements. They do not establish physical target sizes, real network latency or performance on a particular phone.

| Gesture on the original build | Observation | Decision and check |
|---|---|---|
| Double-tap Quit on a 124×35 graphics terminal with an unsaved report | The editor exited without a file. A second tap on a filename also lost the report at 38×20 and 124×35. | Keep file rows and path Apply outside both top decision buttons. [Draft tests](../tests/draft_safety.py) include a concurrent save, explicit rescue, resize and drag. |
| Double-tap the center of Place here or the old single Back footer | A JSON file appeared or the current workflow ran. | Keep closing targets on the left. Exercise every footer cell across widths 22 through 180 in [Rust](../src/ui/tests/touch.rs). |
| Tap Run twice on the event report | Two successful run IDs. A second tap on Stop could restart work. | Keep View until inspection. Give Stop its own area and check the [process count, journal and renderer](../tests/touch_effects.py) across a worker finish. |
| Inspect the event at 22×9 | The first screen had five body rows and no data. | Keep the attempt alongside the status on a short successful record. The first screen now includes two rows of the event. [Copy and compare](../tests/starters.py) the full named input separately. |

The [model](../formal/touch/README.md) describes specific same-cell repetitions at fixed size and release after resize. An intentional keyboard command can start new work. A later gesture after a screen change is a separate interaction. A second experiment changed terminal dimensions between presses. At 22×20 the Fresh item at (9,8) became Apply when a keyboard left ten rows. The next press started a second child. Shrinking to 14 rows put Delete at (7,12) and lost a dirty document. We now pause these decisions until **Review again**. [Resize checks](../tests/resize_safety.py) compare saved bytes and process counts, deliberately trigger a conflicting delete and paste into a held Save a copy form.
