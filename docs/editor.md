# Weave editor reference

[First run](../README.md) · [Keyboard controls](#controls) · [Files](#name-open-and-manage-files) · [Mobile view](#zoom-and-mobile-view) · [Recovery](#retry-just-the-failed-work) · [Engineering references](#engineering-references-and-checks)

Examples use `weave` on your PATH. From the extracted `weave/` folder, run `export PATH="$PWD/bin:$PATH"` once in your terminal. For a source build, use `result/bin` (Nix) or `target/release` (Cargo) in place of `bin`.

## Run without the editor

Validate the [local example](../examples/local.json), then print a JSON report.

```sh
weave validate examples/local.json
weave run examples/local.json --json
```

## Repeat a chain of tasks

Run the [local repeat](../examples/repeat.json). It runs two shell cards three times and prints three `DRAFT` lines. After the first pass, each pass receives the previous one's result.

```sh
weave run examples/repeat.json
weave edit examples/repeat.json
```

Open **Menu → Loops** (**L**) to select a start and an end, set the number of extra passes and choose optional feedback. Only the final pass can send its end value outside the loop. [Build a fixed repeat](routing.md#repeat-a-fixed-number-of-times).

## Choose a branch and retry a draft

Run the [local loop](../examples/loop.json). It uses a JSON seed, two shell commands and an If. No OpenAI API key is needed.

```sh
weave run examples/loop.json
weave edit examples/loop.json
```

It publishes `{"draft":3,"approved":true}`. Press **r**, select **decide** and press **Enter** to see the two retries and the final approval. Change the Loop's limit with **e e** to 2 to see why publication stops.

- **Structured agents** use **e o** on Claude, Codex or Pi. Paste an object such as `{"approved":true,"confidence":0.92,"reason":"All checks passed"}`. Weave infers a schema and validates replies. [Try the Codex example](../examples/structured.json).
- **If** uses **a b**. Set **e e** to `approved` and connect the agent's JSON. The selected port forwards the whole reply.
- **Model decisions** use **e m** on a Decision. [The four-arm example](../examples/decision.json) sends a synthetic brief to OpenAI Decisions, runs up to two qualifying branches in parallel and joins the selected results. Model calls can incur charges. Use **K** or `weave key set` for OS storage. An environment key takes precedence.
- **H** opens worked examples. [See every routing, retry and limit rule](routing.md).

## Name, open and manage files

Use **Menu → Files** or **b**. Choose **New**, clear the suggested name and enter a name or path. **Open** browses directories or accepts a path with **p**. **Recent** lists up to 32 paths. Relative paths start where you launched Weave. The parent directory must exist. Browsing leaves the working directory unchanged.

**Rename** moves the saved file and keeps unsaved edits in your editor. **Duplicate** copies the current draft to an unused name. **Delete** asks for confirmation and removes the file. **u a** lists all runs, including history under an old name. An external edit prevents a stale save, rename or deletion. Save the draft elsewhere with **Space c**. [File operation guarantees](browser.md)

## Zoom and mobile view

Open a vertical workflow on a phone with `weave edit --mobile workflow.json`.
Tap **Flow** on the canvas or press **M** to switch views. Tall, narrow
terminals open in Flow automatically. Tap **Canvas** to return to the graph.

Flow lists cards in dependency order. Each shows its connections, loop and
live status. Swipe vertically, tap the arrow buttons or use **↑** and **↓**
to select a card. Tap the selected card again or press **Enter** to inspect
it. Use **Menu** to edit, wire or manage loops. Placement opens the canvas.
Switching views, zooming and navigating in Flow leave saved positions alone.

On the canvas, **+** or **=** zooms in and **-** zooms out. Tap the header
controls or use **Ctrl+wheel** if your terminal forwards it. **0** or a tap
on the percentage resets the scale to 100%. **f** fits the workflow down to
35%. At overview sizes, tap a card to return to full size and use its ports.
Larger cards show more lines of the prompt. Your terminal controls font size.
The **a** key and **Add** button still add a node.

## From a phone to an agent and back

1. Open a terminal on the development machine, for example over SSH from a phone. Run `weave edit review.json` in the target Git checkout. A new path starts an empty workflow.
2. Tap **Add → Staged diff**, then tap the canvas. Repeat with **Add → Claude**. Tap the diff's **out**, then Claude's **+ in**. Tap **Save**. If the destination is off screen, tap **Targets** after tapping **out**. Or select the source with **Find** and tap **Wire**. You can also drag an item out of **Add** or drag between ports.
3. Give a coding agent the saved file and the instruction below. The checked-in [phone sketch](../examples/phone.json) and [agent edit](../examples/review.json) are the actual before and after files from the acceptance run.

> Read `weave schema` and extend `review.json`. Keep both original nodes, their positions and the existing edge. Add a Codex reviewer of the same `diff.out`. Add Pi with required text inputs named `claude` and `codex`, connected to the corresponding reviews. Leave positions off the two new nodes. Run `weave validate review.json` and leave execution to me.

4. Open `weave edit review.json` on the desktop, or press **o** to reload an open editor. Only missing positions are filled. Press **s** to persist them. A stale save shows a conflict and keeps your draft. **Menu → Save a copy** switches to a new path. Reopen the original explicitly after comparing the files.
5. Check the commands and staged changes before pressing **r** or running `weave run review.json --json`. By default four steps may run concurrently. Each reviewer receives the same staged diff. Pi receives both named results even when the review order changes. On a failed rerun, inspect the failed reviewer and the blocked Pi node with **Enter**.

![A 38-column text terminal after connecting the staged diff to Claude](images/phone.png)

*On the phone, one wire sends the staged diff to Claude. After the agent edit, Claude and Codex read the same diff and Pi combines their reviews.*

![The desktop editor shows both reviewers connected to Pi](images/review.png)

**Run only trusted workflows.** Commands inherit the working directory, permissions and most environment variables of the Weave process. Weave removes `OPENAI_API_KEY` from subprocesses. Sign in to each coding CLI separately. Agent nodes launch `claude`, `codex` and `pi` from PATH with each CLI’s configured permissions and tools. Existing workflows and retries can now edit files or run commands if the CLI allows it. Check those settings before running a workflow. A real run can send staged code to your providers and use your account quota. Opening, laying out, saving and validating never invoke the workflow.

## Retry just the failed work

If Codex fails, select **codex** and open **Menu → Runs & recovery** (**u**). Choose the failed run, then **Retry selected**. Review the commands and tap **Apply**. Weave uses the original diff and the successful Claude review, even if you have staged new changes. Pi runs once both reviews have succeeded. Press **r** on the canvas for a fresh run with today’s index.

Try the same recovery locally. [This shell workflow](../examples/recovery.json) deliberately fails the first review and prints messages to simulate each action. No accounts are needed. Replace `ID` with the run ID Weave prints.

```sh
weave run examples/recovery.json
weave retry ID --from review --dry-run
weave retry ID --from review
weave show ID --history
```

The final output is `Approved ticket-42`. To try the three simulated undo commands, use `weave rollback ID --dry-run` and then `weave rollback ID`. **Rollback runs only the hooks you provide.** A shell or provider can leave effects behind even when it reports failure.

<img src="images/retry-failed.png" width="220" alt="A failed review blocks publication in a phone terminal">
<img src="images/retry-plan.png" width="220" alt="The phone shows two commands to retry and one result to keep">
<img src="images/retry-done.png" width="220" alt="After Apply, all three nodes have succeeded">

*The review fails and blocks publication. Check which steps Weave will retry, then apply the plan to finish the run.*

## Pass a result to the next node

**One wire gives a shell the exact value on stdin.** With `ls -la` as the
first command, the second shell reads a listing. There is no `.shell` field
for `jq` to extract.

1. Connect the first shell’s **out** to a new shell’s **+ in**. Weave names the input `shell` and fills in `{{shell.out}}`.
2. Press **e e** and append ` > test.txt`. The command is now `{{shell.out}} > test.txt`. Press **Enter**, **s**, then **r**.
3. Open `test.txt` in the directory where you launched Weave. The file contains the exact listing, including trailing newlines.

Already wired a custom shell? Replace its command with `cat > test.txt` or
clear the field, press **Tab** and choose a variable. A plain `>` replaces
an existing file. Use `{{shell.out}} | tee test.txt` to keep the listing on
**out** as well. To protect existing files, connect the first shell straight
to **File output** with path `test.txt`, as in [listing.json](../examples/listing.json).

With multiple text or JSON wires, a shell normally reads one object keyed
by input name. In a shell, put variables first to select streams. In a
prompt, put them anywhere. **?** opens the I/O guide. [See the full rules
and JSON syntax](workflows.md#use-a-wired-value).

<img src="images/shell-wire.png" width="215" alt="Two connected shell cards with the automatically inserted variable">
<img src="images/inputs-help.png" width="215" alt="The I/O guide in the phone terminal">

*After wiring the shells, press **?** to check how the second command receives its input.*

## Text, JSON and files

Choose **Add → Inputs** or **Add → Outputs**. Pick a type, tap to place
and use **Edit node** to set the value or path. Every output takes one
matching **in** and passes the same value on to **out**.

| Type | Input | Output |
|---|---|---|
| **Text** | A literal prompt, note or multiline string | Show the result and optionally write it to a file |
| **JSON** | An object with nested values and exact numbers | Show the typed JSON result and optionally write it to a file |
| **File** | Read a regular file during the run | Write the received bytes to a required path |

For files choose **text**, **JSON**, **image**, **audio** or **video** with
**e f**. Match the format at both ends. Media streams through shells as
raw bytes. The inspector shows the type and size. **Overwrite** starts off.
On a successful run a single Text or JSON output sends its exact bytes
to a pipe, so `weave run examples/data.json | jq .options` works.

Try [data.json](../examples/data.json) without an account. [files.json](../examples/files.json)
copies the screenshot through a shell into `weave-review-copy.png` from
the project root. [Read the file and media contract](workflows.md#text-json-and-files).

<img src="images/video-copy.png" width="215" alt="Video input and output succeeded in a phone terminal">
<img src="images/video-details.png" width="215" alt="Video output shows the 112,270-byte result">
<img src="images/video-protected.png" width="215" alt="On rerun, the existing file was protected">

*Inspect the size of the copied video. A second run leaves the existing file intact because Overwrite is off.*

## Controls

| Action | Keyboard |
|---|---|
| Add a node and place it | **a**, choose with arrows, **Enter**, adjust with arrows, **Enter** |
| Add data | **a i** input or **a o** output, then **t** text, **j** JSON or **f** file |
| Edit data or insert a variable | **e e** edits the value, path, prompt or command. **Tab** or **Vars** lists inputs in commands and prompts. |
| Set format or replace a file | **e f** selects the shell or file format. **e w** toggles replacement for a configured output path. |
| Recreate the phone sketch from an empty file | **a d Enter**, **a c Enter**, **Tab w Enter**, **s** |
| Manage files | **b**, then **n** New, **o** Open, **r** Recent, **m** Rename, **c** Duplicate or **d** Delete |
| Add controls | **a b** Decision, **a J** Join, **a l** conditional Loop |
| Manage fixed repeats | **L** or **Menu → Loops** |
| Reasoning effort | **e r** on Claude, Codex or Pi. Pick a level or **d** for the agent’s default. |
| Set a timeout | **e t** sets milliseconds for this node. Leave blank for no timeout. **Ctrl+U**, **Enter** clears a limit. |
| Set a limit or a schema | **e l** max steps, **e o** agent output example |
| Configure a Decision | **e e** boolean path or arms, **e m** mode, **e K** top K, **e a** fallback |
| Select or find | **Tab**, **Shift+Tab**, **n** or **#** then a number and **Enter**. Indices follow file order from 1. Moving leaves them unchanged. Deleting closes gaps. |
| Focus or pan | **F** centres the selection. **p** opens pan controls. Wheel pans vertically, Shift+wheel horizontally. |
| Zoom and fit | **+** or **=** zooms in, **-** zooms out, **0** resets, **f** fits the graph or centres the selection. |
| Switch views | **M** toggles Flow and Canvas. **↑ ↓** select cards in Flow. |
| Move and pan on the canvas | **Arrows** move the selection. **h j k l** pan. |
| Connect | **w** starts at an output, **W** at an input. Drag or tap ports in either order. |
| Disconnect | Tap a wire or its connected input, then **Delete**, **Backspace** or **Delete wire**. Tap again on a shared line to cycle branches. Or press **x** on a card, choose a wire and press **Delete** or **Enter**. |
| Edit, rename, delete | **e** opens fields. **d** deletes the selection and its incident wires. |
| Edit text | **Ctrl+U** clears, **Ctrl+N** inserts a line, **Enter** applies, **Esc** cancels. Multiline paste works in fields. |
| Reuse | **e p** saves a primitive preset. **g** packages a subgraph. Both appear under **a**. |
| Undo or redo | **z** or **y** |
| Validate, run or stop | **v**, **r**. The editor runs its current draft, including unsaved edits. |
| Inspect output, errors and logs | **Enter** or **i**, **Tab** to switch nodes, arrows or Page Up/Down to scroll |
| Hide or show the Inspect sidebar | **I** (Shift+i) or tap **Hide I** / **Inspect I**. |
| Copy | **c** or **Copy** copies the selected result, or the literal, prompt or command before a run. In a field, use **Ctrl+O** or **Copy** for the draft text. |
| Choose a block to copy | In full-screen Inspect, press **C** or tap **Blocks** (**More** on narrow screens). Pick a command, prompt, input, output, error or diagnostic. |
| Recover a saved run | **u**, choose a run, **s** retry selected, **t** retry failures, **m** resume, **f** fresh, **b** rollback, **x** resolve, **y** apply |
| Configure rollback | **e b** edits a primitive’s command. **Space b** toggles automatic rollback on failure. |
| Save or reload | **s** or **o** |
| Switch between graphics and text on a compatible terminal | **t** or tap **KITTY** / **TEXT** in the header |
| All actions, help, back, quit | **Space**, **?** for I/O or **H** for Flow, **Esc**, **q** |

Disconnecting a wire or deleting its source removes the corresponding shell, agent or Join input and its active template references. Undo with **z**. Fixed ports, such as a Text output’s **in**, still need a source. [What happens to templates and presets](workflows.md#use-a-wired-value).

Copy uses the original text, including trailing newlines. It uses `pbcopy` on macOS, `wl-copy` on Wayland or `xclip` on X11. Over SSH or without a working clipboard helper, Weave sends an OSC 52 clipboard request. Your terminal must allow it and may limit the size.

The editor needs at least 22 columns and 9 rows. At narrow widths the inspector opens full-screen. Below 30 columns, **Find** and **Wire** are in **Menu**. Touch needs a terminal that forwards SGR mouse presses and releases.

Weave probes for the [Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) and draws pixel graphics when the terminal also reports usable pixel dimensions. Both renderers use the same hit targets and commands. If a terminal draws the graphics upside down, tap **KITTY** to keep editing in text. We saw this with [SwiftTerm's Core Graphics renderer](verification.md#terminal-and-touch). Use `weave edit --text FILE` to skip discovery or reduce traffic over SSH.

## Engineering references and checks

- [File format, CLI reports and reusable nodes](workflows.md) · [JSON Schema](../schema/workflow-v1.json)
- [Recovery guide](recovery.md) · [Storage decisions](recovery-design.md) · [Storage comparison](../benchmarks/storage/README.md)
- [Routing and limits](routing.md) · [Design decisions](control-flow.md) · [File operations](browser.md)
- [Template invariants](templates.md) · [Media design](data-nodes.md)
- [Original design invariants](invariants.md) · [TLA+ models and counterexamples](../formal/README.md)
- [Replay the recorded Claude, Codex and Pi interactions offline](../tests/recordings/README.md)
- [0.4 verification, measurements and limits](verification-0.4.md) · [Earlier results](verification.md)

Run `nix develop -c ./scripts/check` for formatting, Clippy, Rust tests, schema checks, real subprocesses, PTY acceptance, graphics decoding and TLC. Replays run offline. The [installed provider checks](../tests/recordings/structured/README.md) use locally served replies. [Live captures](../tests/recordings/live-structured/README.md) are opt-in.
