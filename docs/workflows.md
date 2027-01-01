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

## Local and global workflows

By default, Weave uses the file path you supply, relative to your current directory. Use `--global` to keep a named workflow available across projects. A missing name never falls back to the other location.

| Action | Current directory | Global store |
|---|---|---|
| Create a blank draft | `weave create review.json` | `weave create --global review` |
| Open or start a draft | `weave edit review.json` | `weave edit --global review` |
| List workflows | `weave list` | `weave list --global` |
| Run from this directory | `weave run review.json` | `weave run --global review` |
| Delete the file | `weave remove review.json` | `weave remove --global review` |

Use `weave create --global review --from review.json` to copy an existing workflow. Creation refuses to replace a file. Edit saves changes when you press **s**. The CLI removes the specified workflow immediately and keeps its run history. Use `weave runs --global review` to see that history, even after removal.

Global workflows are ordinary JSON files in `$XDG_CONFIG_HOME/weave/workflows` or `~/.config/weave/workflows` if the variable is unset or relative. Use a single name such as `review` or `review.json`. Both refer to the same file. Listing includes readable workflow drafts and skips symbolic links, unrelated files and subdirectories. Add `--json` to either list command for an array of names.

Global runs use your current working directory for commands and relative data paths. You can also use `--global` with `validate`, `layout` and `triggers`. The foreground listener still requires a workflow under its working directory.

## Edit without losing work

- Keep `version`, `nodes`, `edges` and any optional `definitions`, `loops`, `on_failure` and `$schema`. Use [the generated schema](../schema/workflow-v1.json) for field names and shapes. `weave schema` prints it. Weave never fetches `$schema`.
- Preserve IDs and named ports. IDs, port names and definition names match `[A-Za-z_][A-Za-z0-9_-]{0,63}`. The node ID `input` is reserved. IDs are unique in each graph. A rename needs matching edge and loop endpoint edits. The editor does this for you.
- Positions are integer cell coordinates of a card's top left, from −1,000,000 to 1,000,000 on each axis. Omit `position` on new nodes to request placement. Opening computes missing top-level positions in memory. Save or run `weave layout FILE` to persist them. Existing coordinates stay fixed, even if two cards overlap. Screen width, zoom, focus and camera never enter the plan.
- Connect `source.out` or a named Decision arm such as `check.true` to `destination.port`. A source can feed many ports. Each declared input requires exactly one source of the same type, including [loop feedback](#fixed-repeats). Ports can carry `text`, `json`, `image`, `audio` or `video`. Disconnect a wired input before changing its name or type. When connecting to a primitive's **+ in**, the editor can add a typed input named after its source.
- Run `weave validate FILE` after editing. The schema alone cannot check names, types across edges, cycles or the expanded graph. Validation covers unused definitions too. A draft can be empty, have open top-level inputs or temporarily share destinations while you edit a writer preset. Saving and layout accept drafts. Run requires a nonempty, complete graph.

The reader rejects unknown versions, unknown fields and duplicate JSON keys. Saving preserves the graph's meaning. Whitespace, key order and the spelling of defaults may change. Results, logs, camera, undo history and credentials from the process environment stay outside the file.

Weave compares the original bytes before replacing an existing file. On conflict, **Menu → Save a copy** saves your draft and switches the editor to the new path. Compare the files, then reopen the original explicitly with `weave edit review.json`. Saves use a temporary file in the same directory, preserve ordinary permission bits and refuse symlink targets. Weave holds an advisory lock on the parent directory while comparing, syncing the temporary file, publishing it atomically and syncing the directory. A failure before publication leaves the old path unchanged. If the directory sync fails, the new bytes are visible but their durability is uncertain. The editor remembers the published bytes so you can retry Save. A later edit by someone else still causes a conflict. An unrelated writer that ignores this lock can race that interval. Coordinate handoffs or use Git for concurrent edits. Keep workflows on a filesystem with working locks and atomic renames.

## Manage workflow files

Press **b** or **Menu → Files**. Use **n** for New, **o** to browse, **o p** to type a path, **r** for Recent, **m** to rename, **c** to duplicate the draft and **d** to review deletion. Enter alone never confirms deletion. Clear suggestions with **Ctrl+U** or **Clear**. Paths are literal, relative to the process working directory unless absolute. An existing target is never replaced by a create, rename or copy. Across filesystems, use Duplicate and check the new file before deleting the old one.

On a dirty switch choose Save, Discard or Back. Discard takes effect only after a successful open. Remove missing entries from Recent without touching history. Recent stores only paths. Use **u a** to view saved runs from all paths. [File commit and conflict handling](browser.md)

## Task contract

| Task | Required field | Optional fields | Published value |
|---|---|---|---|
| `"kind": "shell"` | `command` | `inputs`, `template`, `output`, `timeout_ms`, `compensate` | Stdout. Defaults to `text`. Set `output` to `json` for checked JSON, or use a media format for raw bytes. |
| `"kind": "claude"`, `"codex"` or `"pi"` | `prompt` | `inputs`, `template`, `model`, `effort`, `service_tier` (Codex only), `timeout_ms`, `compensate`, `output_example` | Nonblank UTF-8 text by default. With an example, a validated JSON object. |
| `"kind": "decision"`, `"mode": "if"` | JSON wire to `in` | `pointer` | Original input on `true` or `false` |
| `"kind": "decision"`, `"mode": "model"` | `arms`, wire to `in` | `format`, `top_k`, `fallback`, `timeout_ms` | Input on each selected arm ID |
| `"kind": "join"` | `inputs` with named text or JSON ports | None | JSON object of active inputs |
| `"kind": "loop"` | `max_iterations`, `seed` and `again` wires | `format` | Initial value or previous feedback on `out` |
| `"kind": "text_input"` | `value` string | None | Literal text |
| `"kind": "json_input"` | `value` object | None | A JSON object |
| `"kind": "file_input"` | `path` | `format`, `timeout_ms` | File contents in the chosen format |
| `"kind": "text_output"`, `"json_output"` | Matching wire to `in` | `path`, `overwrite`, `timeout_ms`, `compensate` | A result and an unchanged copy on `out` |
| `"kind": "file_output"` | `path` and matching wire to `in` | `format`, `overwrite`, `timeout_ms`, `compensate` | The exact value written to disk |
| `"use": "name"` | An entry in `definitions` | None | The preset's output or the package's designated output. |

`inputs` is a map such as `{"patch":"text","counts":"json"}`. Shell, agent and Join tasks take this field. The six data tasks have fixed ports. Omit it for a source. Each invocation runs in Weave's current working directory. A shell step uses `/bin/sh -c -- COMMAND weave`. A command can read files, change the machine or call other programs. Treat workflow files as executable code.

| Receiver | What Weave writes to stdin |
|---|---|
| Shell with no inputs | Immediate EOF |
| Shell with one input | The complete value, including original newlines or media bytes |
| Shell with two or more text or JSON inputs | One JSON object keyed by input name |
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
On a second text or JSON wire, the bare starter returns to `cat` so both
values flow into the default JSON object. A multi-input shell with media
needs an explicit list of streams. Custom commands and prompts stay in place.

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

When you disconnect a wire in the editor, the receiving shell, agent or Join loses that input, even if you deleted the source card. The editor removes active references to that input, not literal text. If no selector remains, a shell uses `cat` with any existing pipe or redirect. A redirect can still overwrite a file with empty data. A prompt made entirely of removed variables becomes `[input removed]`. Check the edited instruction before running. Editing a preset this way detaches just that instance. Fixed ports and subgraph interfaces do not change. A Join needs at least one input.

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

[The adapters](../src/adapter.rs) invoke the CLIs on PATH in fresh, noninteractive sessions. Each CLI controls its own sandbox, approvals, tools, MCP servers, extensions and project settings. Weave does not answer approval prompts. A CLI can deny an operation that requires interactive approval. These settings apply to existing workflows and retries too. A node’s optional model is passed as a single `--model` argument. A real run needs configured providers and can use quota. There is no host sandbox in the runner. The [local provider test](../tests/providers.py) has its own isolated environment.

Set `"effort": "high"` on an agent task to override its reasoning effort, or use **e r** in the editor. Omit `effort` or set it to `"default"` to send no override. Choose a level supported by both the installed CLI and the selected model.

| Agent | Override | Levels |
|---|---|---|
| Claude | `--effort` | low, medium, high, xhigh, max |
| Codex | `-c model_reasoning_effort="…"` | none, minimal, low, medium, high, xhigh, max, ultra, persistent |
| Pi | `--thinking` | off, minimal, low, medium, high, xhigh, max |

For a Codex model that supports both tiers, such as `gpt-6.2-sol` or `gpt-6.3-astra`, set `"service_tier": "standard"` or `"service_tier": "fast"`. Weave passes the choice to `codex exec --service-tier`. Fast can use more quota. Omit the field to keep the model’s configured default, including a preference for Fast.

Weave checks model IDs offline against the models advertising Fast in the bundled Codex 0.180 catalog. If you leave `model` unset or use an unlisted model, omit `service_tier` too.

## Conditional and structured workflows

See [the routing guide](routing.md) for thresholds, schemas, loops and limits. The [conditional loop example](../examples/loop.json) repeats the region between a Loop and its exclusive feedback Decision. `max_iterations` includes the first round. A feedback arm cannot also be an exit.

Configure a positive `max_steps` alongside a node's `id` and `task`, including on a preset instance. For a package set it on individual members. Every committed start of that logical primitive in this run consumes one, including an interrupted or failed attempt. The same budget covers all its occurrences, such as `review/@2`.

### Fixed repeats

The optional top-level `loops` array names start and end cards by node ID. This is the loop entry from [repeat.json](../examples/repeat.json).

```json
{ "start": "draft", "end": "review", "repeats": 2, "feedback": "draft.loop" }
```

`repeats` is an integer from 0 through 255. The count includes only extra passes. A loop with `repeats: 0` runs once. The loop covers every card on a path from `start` to `end`, including both endpoints. The endpoints may refer to the same card. Regions cannot overlap or nest, and the fully expanded workflow must fit 256 steps. The end must have an ordinary `out` port. Only that port may send a value outside the region, and it sends the final pass's value. Put native file writes after the loop to write a destination once.

Omit `feedback` to repeat with only the wired inputs. To carry a value between passes, set `feedback` to `start.port`, where the start declares an unwired `text` or `json` input of the same type as the end's `out`. The first pass receives empty text or `{}`. Subsequent passes receive the preceding end's exact output. A skipped or failed end prevents further passes and publication.

## Text, JSON and files

Choose **a i** for an input or **a o** for an output. Then choose **t**, **j**
or **f** and press **Enter** to place it. **e e** edits the main field.
**Ctrl+N** adds a line. Paste works for multiline values. **? → Data** opens
the same guide on a narrow screen.

A complete example that writes the text of a prompt and also returns it follows.

```json
{
  "version": 1,
  "nodes": [
    {"id":"draft","task":{"kind":"text_input","value":"Check the tests.\n"}},
    {"id":"save","task":{"kind":"text_output","path":"prompt.txt"}}
  ],
  "edges": [{"from":"draft.out","to":"save.in"}]
}
```

- **Literal values.** Text sends its contents unchanged. Braces stay literal in data. Use a JSON object directly, for example `"value":{"id":42,"tags":["rust"]}`. The editor removes insignificant whitespace from inline objects. It preserves number spellings and string contents. Use **File input → JSON** to keep file whitespace or accept a top-level array or scalar. Inline objects reject duplicate keys and the parser’s reserved key `$serde_json::private::RawValue`.
- **Prompts.** Wire a Text input named `brief` to an agent. Insert `{{brief.out}}` from **Vars**. The agent receives the text where the token appears. It also receives any other unmentioned text or JSON inputs as a named JSON object. The agent adapters do not accept media.
- **Files.** Paths are literal. Relative paths start in Weave’s working directory. Use an existing parent directory and a regular file, with no symlink at the leaf. Nothing expands `~`, environment names or variables in a path. Choose **e f** to set `format` on files and `output` on shells. The default is `text`. Filenames do not determine types.
- **Media.** Choose `image`, `audio` or `video`. Connect compatible file nodes directly or send the bytes through a shell with the corresponding input type. Set the shell’s output to match what its command produces. For example, `{{clip.out}} | ffmpeg -v error -i pipe:0 -vf 'select=not(n)' -f image2pipe -vcodec png pipe:1` extracts the first frame of a streamable video as a PNG. The filter reads the whole stream. Stopping after one frame with `-frames:v 1` can close stdin early and fail the step. Some video containers require seeking. Use a streamable input, such as MP4 with its index at the start. Weave trusts the declared media type and does no codec detection. The inspector shows format and size. See [files.json](../examples/files.json).
- **Output paths.** Text and JSON outputs can just return a result. Add a path to write a file as well. File output always needs a path. Writers stage and sync a private file, publish it atomically and sync the directory. Existing files are protected unless you enable **e w** or `"overwrite":true`. Even with overwrite enabled, a native writer refuses to replace another readable Weave document. Replacing a data file creates a new inode with private permissions. Changing the path in the editor turns overwrite off. Shell redirects and commands such as `tee` follow the shell’s own rules.
- **Conflicts.** Validation rejects two writers at the same destination, a writer targeting the workflow, access to Weave’s private state and unordered reads and writes of one file. A read followed by a dependent write can deliberately update the same path. Filesystem alias checks run again before execution. They assume stable directories and cannot see arbitrary shell effects. To reuse a writer preset, place the copy, press **e e** to detach it and set a different destination. Review any rollback command tied to the old path.
- **Results.** Without `--json`, explicit Text and JSON outputs select which results to display. A single result on a successful run sends exact bytes to a pipe or redirected stdout with no extra newline. Weave suppresses explicit piped results after failure or rollback. Inside a fixed repeat, only a result at the final end is published. If every selected result is internal, stdout stays empty. Terminal and multi-result views are labelled. Without explicit results the CLI shows successful steps, with fixed repeats represented by their successful final ends. Use `--json` to inspect every occurrence.

Read [the retry and file durability rules](recovery.md#files-and-retries)
before enabling replacement. Try [data.json](../examples/data.json) or
[listing.json](../examples/listing.json) without an account.

### Recovery options

`on_failure` is a workflow field. Omit it or set it to `"keep"` to retain results for retry. Set it to `"rollback"` for automatic compensation after a new failure. Process and output tasks may include a nonempty `compensate` shell command. It receives that step’s original successful value on stdin. A package uses the hooks on its expanded members. [Read the recovery contract](recovery.md) before running a workflow with side effects.

## Build reusable nodes

**Preset.** Select a primitive, press **e p**, then press **Enter** to accept the suggested name. To use your own name, press **Ctrl+U** before typing it. Press **a** to place an instance. Use **e → Detach and edit this copy** to customise one instance. Editing the named definition in JSON changes every instance that still references it.

**Subgraph.** Select the desired final node, press **g**, then choose which upstream members belong inside. Source nodes start outside. Each outside sender becomes one typed input named after that sender, shared across any internal fan-out. Press **g** again, use **Ctrl+U** to replace the suggested name and press **Enter**. The original nodes stay on the canvas. Place an instance with **a**. For each input, select the upstream sender, press **w** and choose the input on the new instance. Save with **s**.

For example, package the [review graph](../examples/review.json) at `pi` with both reviewers included and `diff` outside. Name it `review_pair`. An instance has task `{"use":"review_pair"}` and one input `diff`. Select `diff`, press **w** and choose `review_pair.diff`. On each run, two fresh reviewers feed the synthesis exposed as `review_pair.out`. Keeping the original branch connected and adding a second instance runs both branches.

The [local workflow](../examples/local.json) shows both kinds of definition. A package declares `inputs`, `nodes`, `edges` and `output`. Bind external values as `input.name` in internal edges. Every declared input must be used, and every member must contribute to the designated `node.out`. Nested uses are allowed. Recursion and cycles are rejected. All package inputs must succeed before any member starts. Expanded step IDs use `/`, for example `heading/prefix`.

## Execution and diagnostics

`weave` opens `workflow.json`. `weave edit FILE` opens or creates another path. The editor runs its current draft. `weave run FILE` reads the saved file. Both accept `-j N` for 1–32 workers, default 4. `-j 1` serialises independent branches.

Each new run starts empty. By default, a validated graph, its results and diagnostics go into a private local SQLite database. Use `weave run FILE --ephemeral` to skip it. An explicit [retry](recovery.md#choose-what-to-run) keeps the successful results of the chosen run. A pending node starts when all required current inputs succeed. Inactive required inputs skip the node. Join waits for the selected subset. A failed active input blocks a dependent once its remaining guards cannot exclude it. The reason names a direct prerequisite. Other branches continue. Observe live output with **Enter** and switch nodes with **Tab**. Press **r** on the canvas or **Ctrl+C** to stop a run. Live previews are bounded and can skip intermediate chunks. Only successful completion publishes a value.

`weave run FILE --json` writes a single report to stdout. The top-level `success` covers every expanded step. `outputs` maps public node IDs to their occurrence IDs. For instance, read the result of `heading` as `report.nodes[report.outputs.heading].output`. Text and JSON steps store `output` as a string. Media uses a descriptor with `format`, `bytes`, private artifact `id` and `crc32`. Use a file output to export it. When present, `results` lists the explicit Text and JSON outputs. Failed, limited or blocked steps have `error`. A skipped step has `reason` and no value. Decision records include `decision.scores`, `decision.selected` and `decision.reasons`.

For conditional loops `outputs` points to the last active occurrence, including a failure or limit. When none ran it points at the first occurrence. For a fixed repeat, the end points to its last planned occurrence even if that pass never runs. Use the qualified records in `nodes` to inspect each pass. Check status before reading any output.

Every step has `status`, `attempt`, `stderr` and `elapsed_ms`. A durable report also identifies the run by `run_id` and `revision`. The `rollback` map records undo attempts separately. A file or validation error has top-level `error` and empty maps. Invalid command-line arguments exit with a usage diagnostic on stderr before JSON reporting starts. Without `--json`, changes of state go to stderr and successful results go to stdout.

| Exit | Meaning |
|---|---|
| 0 | All forward steps succeeded or skipped, or the requested operation such as manual rollback completed |
| 1 | Execution failed, even if automatic rollback completed |
| 2 | Invalid invocation, unreadable file, validation error, rejected operation or storage error. Inspect the run before restarting after a storage error |
| 130 | Interrupted execution |

## Bounds

- The file and expanded instructions each have an 8 MiB limit. A workflow supports 128 definitions, 16 levels of package nesting, 256 expanded steps and 32 input ports per node. Commands are limited to 96 KiB.
- Weave sets **no deadline** unless you specify `timeout_ms` (1 to 86,400,000 ms) on a task. This limit covers process start, input, output and observed exit. You can still stop a run with **Ctrl+C**. Other tools and providers may impose their own limits. A blocked OS call can delay cleanup. Configure commands to wait for work they start.
- Combined text and JSON stdin is limited to 8 MiB. Text and JSON values over 1 MiB, invalid UTF-8, malformed declared JSON, incomplete input delivery or a nonzero exit fail the step. Raw media streams use bounded buffers and need sufficient disk, with no text size limit. The runner keeps the last 16 KiB of stderr. A failed exit with empty stderr can include the last 1 KiB of stdout in the error.
- The runner gives inherited output pipes 250 ms to close after observing the child exit. It cleans up the process group and reaps its direct child. A descendant that deliberately leaves the group can escape cleanup. Process cancellation cannot reverse side effects already performed.
