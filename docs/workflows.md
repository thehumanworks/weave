# Authoring workflows

A workflow is a UTF-8 JSON object. Start from [the tap-only sketch](../examples/phone.json), the [two-reviewer extension](../examples/review.json) or this complete local pipeline.

```json
{
  "version": 1,
  "nodes": [
    {
      "id": "source",
      "task": { "kind": "shell", "command": "printf 'hello\\n'", "output": "text" },
      "position": { "x": 2, "y": 3 }
    },
    {
      "id": "upper",
      "task": {
        "kind": "shell",
        "command": "tr '[:lower:]' '[:upper:]'",
        "inputs": { "message": "text" }
      }
    }
  ],
  "edges": [{ "from": "source.out", "to": "upper.message" }]
}
```

Save it as `hello.json`. The following commands check it, persist a position for `upper` and run the pipeline. The last command prints a report with `HELLO\n` in `nodes.upper.output`.

```sh
weave validate hello.json
weave layout hello.json
weave run hello.json --json
```

## Edit without losing work

- Keep `version`, `nodes`, `edges` and any optional `definitions`, `on_failure` and `$schema`. Use [the generated schema](../schema/workflow-v1.json) for field names and shapes. `weave schema` prints it. Weave never fetches `$schema`.
- Preserve IDs and named ports. IDs, port names and definition names match `[A-Za-z_][A-Za-z0-9_-]{0,63}`. The node ID `input` is reserved. IDs are unique in each graph. A rename needs matching endpoint edits. The editor does this for you.
- Positions are integer cell coordinates of a card's top left, from −1,000,000 to 1,000,000 on each axis. Omit `position` on new nodes to request placement. Opening computes missing top-level positions in memory. Save or run `weave layout FILE` to persist them. Existing coordinates stay fixed, even if two cards overlap. Screen width, zoom, focus and camera never enter the plan.
- Connect `source.out` to `destination.port`. A source can feed many ports. Each declared input requires exactly one edge with an identical type, either `text` or `json`. Disconnect a wired input before changing its name or type. When connecting to a primitive's **+ in**, the editor can add a typed input named after its source.
- Run `weave validate FILE` after editing. The schema alone cannot check names, types across edges, cycles or the expanded graph. Validation covers unused definitions too. A draft can be empty or have open top-level inputs. Saving and layout accept drafts. Run requires a nonempty, complete graph.

The reader rejects unknown versions, unknown fields and duplicate JSON keys. Saving preserves the graph's meaning. Whitespace, key order and the spelling of defaults may change. Results, logs, camera, undo history and credentials from the process environment stay outside the file.

Weave compares the original bytes before replacing an existing file. On conflict, **Menu → Save a copy** saves your draft and switches the editor to the new path. Compare the files, then reopen the original explicitly with `weave edit review.json`. Saves use a temporary file in the same directory, preserve ordinary permission bits and refuse symlink targets. Weave holds an advisory lock on the parent directory while comparing, syncing the temporary file, publishing it atomically and syncing the directory. A failure before publication leaves the old path unchanged. If the directory sync fails, the new bytes are visible but their durability is uncertain. The editor remembers the published bytes so you can retry Save. A later edit by someone else still causes a conflict. An unrelated writer that ignores this lock can race that interval. Coordinate handoffs or use Git for concurrent edits. Keep workflows on a filesystem with working locks and atomic renames.

## Task contract

| Task | Required field | Optional fields | Published value |
|---|---|---|---|
| `"kind": "shell"` | `command` | `inputs`, `template`, `output`, `timeout_ms`, `compensate` | UTF-8 stdout. Set `output` to `"json"` to require a JSON value. Default is `"text"`. |
| `"kind": "claude"`, `"codex"` or `"pi"` | `prompt` | `inputs`, `template`, `model`, `timeout_ms`, `compensate` | Nonblank UTF-8 stdout as text. |
| `"use": "name"` | An entry in `definitions` | None | The preset's output or the package's designated output. |

`inputs` is a map such as `{"patch":"text","counts":"json"}`. Omit it for a source. Each invocation runs in Weave's current working directory. A shell step uses `/bin/sh -c -- COMMAND weave`. A command can read files, change the machine or call other programs. Treat workflow files as executable code.

| Receiver | What Weave writes to stdin |
|---|---|
| Shell with no inputs | Immediate EOF |
| Shell with one input | The complete source stdout, with its original newlines |
| Shell with two or more inputs | One JSON object keyed by input name |
| Agent with no inputs | The configured prompt |
| Agent with inputs | The prompt, then `\n\nInputs (JSON):\n`, then the named JSON object |

The object uses sorted port names. Text becomes an escaped JSON string. JSON values stay typed, including large numbers. The binder never substitutes data into a shell command or an argument. Model input can still contain hostile instructions. Review prompts, provider settings and the data being sent.

### Use a wired value

A wire carries the successful `out` value. The receiver names it. For an edge
from `listing.out` to `save.shell`, **save** sees `{{shell.out}}`. A new input
takes the sender’s name when available. Its name stays the same if you rename
the sender. Press **Enter** to inspect the mapping. In **Edit → Command** or
**Edit → Prompt**, choose **Vars** or press **Tab** to insert a reference.
Tap **Menu → Help** or press **?** for worked examples inside the editor.

For a new shell, the first wire replaces the default `cat` with the variable.
On a second wire, the bare starter returns to `cat` so both values flow into
the default JSON object. Custom commands and prompts stay in place.

| Goal | Receiving command or prompt |
|---|---|
| Save one raw listing from `ls -la` | `cat > test.txt` or `{{shell.out}} > test.txt` |
| Append to a file | `{{shell.out}} >> test.txt` |
| Save and keep the listing on `out` | `{{shell.out}} \| tee test.txt` |
| Concatenate two streams and sort them | `{{a.out}} {{b.out}} \| sort` |
| Use one value from the default multi-wire JSON object | `jq -j .shell > test.txt` |
| Include results in a prompt | `Compare {{a.out}} with {{b.out}}.` |

A shell reference goes at the **start**. It selects a stream, like `cat`.
Weave feeds the selected values to stdin in the order written, without
separators. Follow the references with a redirect or a pipe, or leave them
alone to forward their contents. The shell sees the command you wrote and
never evaluates a filename or model reply as shell source. A plain redirect
leaves an empty stdout. A single listing is plain text, so `jq` cannot look
up a `.shell` member in it.

A prompt reference can go anywhere. Weave inserts the exact value once.
Unmentioned inputs still follow the prompt as named JSON. A shell template
ignores unselected streams. In both cases **every wire is required**.
If a source fails, its consumers cannot run. stderr is a separate log.

For hand-edited JSON, enable templates explicitly. The editor sets this flag
for you. Older documents without the flag keep literal double braces.

```json
{
  "kind": "shell",
  "command": "{{shell.out}} > test.txt",
  "template": true,
  "inputs": {"shell": "text"}
}
```

In the review example, if Claude prints `Check bounds` and Codex prints `Add tests`, each with a trailing newline, the last line sent to Pi is identical in either order.

```json
{"claude":"Check bounds\n","codex":"Add tests\n"}
```

[The adapters](../src/adapter.rs) invoke the CLIs on PATH in noninteractive mode with fresh sessions and restricted tool options. They pass a configured model as a single `--model` argument. Pi's `--offline` flag still allows inference requests. A real run needs configured providers and can use quota. There is no host sandbox in the runner. The [local provider test](../tests/providers.py) has its own isolated environment.

### Recovery options

`on_failure` is a workflow field. Omit it or set it to `"keep"` to retain results for retry. Set it to `"rollback"` for automatic compensation after a new failure. A primitive may include a nonempty `compensate` shell command. It receives that step’s original successful stdout on stdin. A package uses the hooks on its expanded members. [Read the recovery contract](recovery.md) before running a workflow with side effects.

## Build reusable nodes

**Preset.** Select a primitive, press **e p**, then press **Enter** to accept the suggested name. To use your own name, press **Ctrl+U** before typing it. Press **a** to place an instance. Use **e → Detach and edit this copy** to customise one instance. Editing the named definition in JSON changes every instance that still references it.

**Subgraph.** Select the desired final node, press **g**, then choose which upstream members belong inside. Source nodes start outside. Each outside sender becomes one typed input named after that sender, shared across any internal fan-out. Press **g** again, use **Ctrl+U** to replace the suggested name and press **Enter**. The original nodes stay on the canvas. Place an instance with **a**. For each input, select the upstream sender, press **w** and choose the input on the new instance. Save with **s**.

For example, package the [review graph](../examples/review.json) at `pi` with both reviewers included and `diff` outside. Name it `review_pair`. An instance has task `{"use":"review_pair"}` and one input `diff`. Select `diff`, press **w** and choose `review_pair.diff`. On each run, two fresh reviewers feed the synthesis exposed as `review_pair.out`. Keeping the original branch connected and adding a second instance runs both branches.

The [local workflow](../examples/local.json) shows both kinds of definition. A package declares `inputs`, `nodes`, `edges` and `output`. Bind external values as `input.name` in internal edges. Every declared input must be used, and every member must contribute to the designated `node.out`. Nested uses are allowed. Recursion and cycles are rejected. All package inputs must succeed before any member starts. Expanded step IDs use `/`, for example `heading/prefix`.

## Execution and diagnostics

`weave` opens `workflow.json`. `weave edit FILE` opens or creates another path. The editor runs its current draft. `weave run FILE` reads the saved file. Both accept `-j N` for 1–32 workers, default 4. `-j 1` serialises independent branches.

Each new run starts empty. By default, a validated graph, its results and diagnostics go into a private local SQLite database. Use `weave run FILE --ephemeral` to skip it. An explicit [retry](recovery.md#choose-what-to-run) keeps the successful results of the chosen run. A pending node starts after all its current prerequisites succeed. A failed, cancelled or blocked prerequisite immediately blocks its pending descendants. The reason names a direct prerequisite. Other branches continue. Observe live output with **Enter** and switch nodes with **Tab**. Press **r** on the canvas or **Ctrl+C** to stop a run. Live previews are bounded and can skip intermediate chunks. Only successful completion publishes a value.

`weave run FILE --json` writes a single report to stdout. The top-level `success` covers every expanded step. `outputs` maps public node IDs to the steps that publish them. For instance, read the result of `heading` as `report.nodes[report.outputs.heading].output`. A successful step has `output` as a string, including when it contains JSON. Failed or blocked steps have `error`. Every step has `status`, `attempt`, `stderr` and `elapsed_ms`. A durable report also identifies the run by `run_id` and `revision`. The `rollback` map records undo attempts separately. A file or validation error has top-level `error` and empty maps. Invalid command-line arguments exit with a usage diagnostic on stderr before JSON reporting starts. Without `--json`, changes of state go to stderr and successful results go to stdout.

| Exit | Meaning |
|---|---|
| 0 | All forward steps succeeded, or the requested operation such as manual rollback completed |
| 1 | Execution failed, even if automatic rollback completed |
| 2 | Invalid invocation, unreadable file, validation error, rejected operation or storage error. Inspect the run before restarting after a storage error |
| 130 | Interrupted execution |

## Bounds

- The file and expanded instructions each have an 8 MiB limit. A workflow supports 128 definitions, 16 levels of package nesting, 256 expanded steps and 32 input ports per node. Commands are limited to 96 KiB.
- A deadline defaults to 300,000 ms per primitive and may be set from 1 to 86,400,000 ms. It covers process start, input, output and observed exit. A blocked OS call can delay cleanup. Configure commands to wait for work they start.
- Combined stdin is limited to 8 MiB. Output over 1 MiB, invalid UTF-8, malformed declared JSON, incomplete input delivery or a nonzero exit fails the step. The runner keeps the last 16 KiB of stderr. A failed exit with empty stderr can include the last 1 KiB of stdout in the error.
- The runner gives inherited output pipes 250 ms to close after observing the child exit. It cleans up the process group and reaps its direct child. A descendant that deliberately leaves the group can escape cleanup. Process cancellation cannot reverse side effects already performed.
