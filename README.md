# Weave

Weave is a native terminal editor and runner for graphs of shell commands, Claude Code, Codex and Pi. A single versioned JSON file carries the tasks, named connections and canvas positions between a phone, a coding agent and a desktop. The editor and CLI save each run separately, so you can [retry a failed branch, resume interrupted work or roll back](docs/recovery.md).

![The agent-extended staged review open in the running editor, with two paths from the diff and two distinct inputs to Pi](docs/images/review.png)

## Try it without an account

From the extracted native bundle, open the `weave` directory and start the [local example](examples/local.json).

```sh
export PATH="$PWD/bin:$PATH"
weave edit examples/local.json
```

From a source checkout on macOS or Linux, build with Nix first.

```sh
nix build
export PATH="$PWD/result/bin:$PATH"
weave edit examples/local.json
```

You can also use `cargo build --release --locked` and the resulting `target/release/weave`. Weave needs a UTF-8 terminal. The local example uses ordinary POSIX commands and no model provider.

Press **r**. Select **combine** with Shift+Tab from the first node and press **Enter**. The output should contain an uppercase heading and the number 2. Press **Esc** to go back and **q** to quit. Try the same graph headlessly.

```sh
weave validate examples/local.json
weave run examples/local.json --json
```

![The successful shell workflow and the typed result shown in the inspector](docs/images/local.png)

**Saved runs contain code, prompts, output and diagnostics in plaintext.** They stay in your private local state directory. Use `weave run FILE --ephemeral` for a run without history. [Storage, deletion and limits](docs/recovery.md#where-data-lives).

## From a phone to an agent and back

1. Open a terminal on the development machine, for example over SSH from a phone. Run `weave edit review.json` in the target Git checkout. A new path starts an empty workflow.
2. Tap **Add → Staged diff**, then tap the canvas. Repeat with **Add → Claude**. Tap the diff's **out**, then Claude's **+ in**. Tap **Save**. If the destination is off screen, tap **Targets** after tapping **out**. Or select the source with **Find** and tap **Wire**. You can also drag an item out of **Add** or drag between ports.
3. Give a coding agent the saved file and the instruction below. The checked-in [phone sketch](examples/phone.json) and [agent edit](examples/review.json) are the actual before and after files from the acceptance run.

> Read `weave schema` and extend `review.json`. Keep both original nodes, their positions and the existing edge. Add a Codex reviewer of the same `diff.out`. Add Pi with required text inputs named `claude` and `codex`, connected to the corresponding reviews. Leave positions off the two new nodes. Run `weave validate review.json` and leave execution to me.

4. Open `weave edit review.json` on the desktop, or press **o** to reload an open editor. Only missing positions are filled. Press **s** to persist them. A stale save shows a conflict and keeps your draft. **Menu → Save a copy** switches to a new path. Reopen the original explicitly after comparing the files.
5. Check the commands and staged changes before pressing **r** or running `weave run review.json --json`. By default four steps may run concurrently. Each reviewer receives the same staged diff. Pi receives both named results even when the review order changes. On a failed rerun, inspect the failed reviewer and the blocked Pi node with **Enter**.

![A 38-column text terminal after connecting the staged diff to Claude](docs/images/phone.png)

**Run only trusted workflows.** Commands inherit the working directory, environment and permissions of the Weave process. Agent nodes launch the installed `claude`, `codex` and `pi` executables from PATH. Configure them first. A real run can send staged code to your providers and use your account quota. Opening, laying out, saving and validating never invoke the workflow.

## Retry just the failed work

If Codex fails, select **codex** and open **Menu → Runs & recovery** (**u**). Choose the failed run, then **Retry selected**. Review the commands and tap **Apply**. Weave uses the original diff and the successful Claude review, even if you have staged new changes. Pi runs once both reviews have succeeded. Press **r** on the canvas for a fresh run with today’s index.

Try the same recovery locally. [This shell workflow](examples/recovery.json) deliberately fails the first review and prints messages to simulate each action. No accounts are needed. Replace `ID` with the run ID Weave prints.

```sh
weave run examples/recovery.json
weave retry ID --from review --dry-run
weave retry ID --from review
weave show ID --history
```

The final output is `Approved ticket-42`. To try the three simulated undo commands, use `weave rollback ID --dry-run` and then `weave rollback ID`. **Rollback runs only the hooks you provide.** A shell or provider can leave effects behind even when it reports failure.

<img src="docs/images/retry-failed.png" width="220" alt="A failed review blocks publication in a phone terminal">
<img src="docs/images/retry-plan.png" width="220" alt="The phone shows two commands to retry and one result to keep">
<img src="docs/images/retry-done.png" width="220" alt="After Apply, all three nodes have succeeded">

## Pass a result to the next node

Connect a shell running `ls -la` to a new shell. Weave fills in `{{shell.out}}`.
Press **e e**, append ` > test.txt` and press **Enter**. The resulting command
`{{shell.out}} > test.txt` writes the exact listing in the directory where you
started Weave. Use `{{shell.out}} | tee test.txt` to forward it as well.

One wire already puts the listing on stdin, so `cat > test.txt` also works.
Multiple wires normally send a named JSON object. **Tab** or **Vars** in a command
or prompt shows the variables for that node. **?** opens the I/O guide.
[See the binding rules and JSON syntax](docs/workflows.md#use-a-wired-value).

## Controls

| Action | Keyboard |
|---|---|
| Add a node and place it | **a**, choose with arrows, **Enter**, adjust with arrows, **Enter** |
| Recreate the phone sketch from an empty file | **a d Enter**, **a c Enter**, **Tab w Enter**, **s** |
| Select or find | **Tab**, **Shift+Tab**, **n** |
| Move, pan, frame | **Arrows** move the selection. **h j k l** pan. **f** fits the graph if possible or centres the selection. |
| Connect or disconnect | **w** lists compatible free ports and new inputs. **x** removes a wire. |
| Edit, rename, delete | **e** opens fields. **d** deletes the selection and its incident wires. |
| Edit text | **Ctrl+U** clears, **Ctrl+N** inserts a line, **Enter** applies, **Esc** cancels. Multiline paste works in fields. |
| Reuse | **e p** saves a primitive preset. **g** packages a subgraph. Both appear under **a**. |
| Undo or redo | **z** or **y** |
| Validate, run or stop | **v**, **r**. The editor runs its current draft, including unsaved edits. |
| Inspect output, errors and logs | **Enter** or **i**, **Tab** to switch nodes, arrows or Page Up/Down to scroll |
| Recover a saved run | **u**, choose a run, **s** retry selected, **t** retry failures, **m** resume, **f** fresh, **b** rollback, **x** resolve, **y** apply |
| Configure rollback | **e b** edits a primitive’s command. **Space b** toggles automatic rollback on failure. |
| Save or reload | **s** or **o** |
| Switch between graphics and text on a compatible terminal | **t** or tap **KITTY** / **TEXT** in the header |
| All actions, help, back, quit | **Space**, **?**, **Esc**, **q** |

The editor needs at least 22 columns and 9 rows. At narrow widths the inspector opens full-screen. Below 30 columns, **Find** and **Wire** are in **Menu**. Touch needs a terminal that forwards SGR mouse presses and releases.

Weave probes for the [Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) and draws pixel graphics when the terminal also reports usable pixel dimensions. Both renderers use the same hit targets and commands. If a terminal draws the graphics upside down, tap **KITTY** to keep editing in text. We saw this with [SwiftTerm's Core Graphics renderer](docs/verification.md#terminal-and-touch). Use `weave edit --text FILE` to skip discovery or reduce traffic over SSH.

## Reference and checks

- [File format, CLI reports and reusable nodes](docs/workflows.md) · [JSON Schema](schema/workflow-v1.json)
- [Recovery guide](docs/recovery.md) · [Storage decisions](docs/recovery-design.md) · [Storage comparison](benchmarks/storage/README.md)
- [Original design invariants](docs/invariants.md) · [TLA+ models and counterexamples](formal/README.md)
- [Replay the recorded Claude, Codex and Pi interactions offline](tests/recordings/README.md)
- [Verification, measurements and limits](docs/verification.md)

Run `nix develop -c ./scripts/check` for formatting, Clippy, Rust tests, schema checks, real subprocesses, PTY acceptance, graphics decoding and TLC. The provider test is separate and uses locally served replies.
