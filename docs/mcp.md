# Build and run workflows with an assistant

Weave includes a local [Model Context Protocol](https://modelcontextprotocol.io/specification/2026-07-28) server. Your client launches `weave mcp` as a subprocess. It reads and writes one UTF-8 JSON-RPC message per line. It has no listening port and needs no API key or separate server install.

**Plain `weave mcp` supports creation, edits and runs.** Start in a directory you choose, even an empty one. The assistant can inspect workflow structure by name and request changes. Each save and each run requires a separate local grant. To keep the earlier text-only behavior, use `weave mcp --read-only`.

[Connect a client](#connect-a-client) · [Create and run](#create-and-run-a-workflow) · [Edit a sketch](#propose-an-edit-to-one-file) · [Restrict access](#choose-the-scope) · [Recover](#recover-a-saved-run)

## Try it offline

From the extracted bundle, run this example with Python 3. For a Cargo release build substitute `target/release/weave`, for a debug build `target/debug/weave` and for Nix `result/bin/weave`. It sends [the phone sketch](../examples/phone.json) as text, checks the expanded plan and exits on EOF.

```sh
python3 - <<'PY'
import json, pathlib, subprocess
request = {
    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
    "params": {
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {}
        },
        "name": "weave_inspect",
        "arguments": {"document": pathlib.Path("examples/phone.json").read_text()}
    }
}
reply = subprocess.check_output(
    ["./bin/weave", "mcp"], input=json.dumps(request) + "\n", text=True, timeout=10
)
view = json.loads(reply)["result"]["structuredContent"]
for step in view["steps"]:
    print(step["id"], step["inputs"], step["effects"])
PY
```

You should see a shell card called `diff` and an agent called `claude`. The latter has a text input named `diff` connected to `diff.out`. This check never reads the Git index or starts an agent.

## Connect a client

Choose a directory for your sketches. The server and the terminal you use for approval need the same working directory and private state location (`WEAVE_STATE_DIR` if set). Replace the absolute paths below. For [Codex](https://developers.openai.com/codex/mcp), use this entry in `config.toml`.

```toml
[mcp_servers.weave]
command = "/absolute/path/to/weave"
args = ["mcp"]
cwd = "/absolute/path/to/sketches"
```

For clients with an `mcpServers` configuration such as [Claude Code](https://code.claude.com/docs/en/mcp), use this shape when the client starts the server in your chosen directory.

```json
{
  "mcpServers": {
    "weave": {
      "type": "stdio",
      "command": "/absolute/path/to/weave",
      "args": ["mcp"]
    }
  }
}
```

If the client starts servers elsewhere, use a local launcher that changes to your sketch directory and runs `exec /absolute/path/to/weave mcp`. Check the directory in the local review before granting anything. The host may send attached data and tool results to a model provider. Keep secrets out of workflow files. Treat prompts, commands and model output as data.

## Create and run a workflow

In an empty sketch directory, ask your assistant to propose this example. The workflow itself runs offline.

> Use weave_create to propose greeting.json with a text_input called hello containing “Hello Weave” wired to a text_output called result. Show me the proposal ID and wait for my local approval.

The `weave_create` arguments look like this. Supply `document` as the original v1 JSON **string** so Weave can detect duplicate keys.

```json
{
  "file": "greeting.json",
  "document": "{\"version\":1,\"nodes\":[{\"id\":\"hello\",\"task\":{\"kind\":\"text_input\",\"value\":\"Hello Weave\"}},{\"id\":\"result\",\"task\":{\"kind\":\"text_output\"}}],\"edges\":[{\"from\":\"hello.out\",\"to\":\"result.in\"}]}"
}
```

1. **Review the new file.** In the same directory run `weave approve ID`, replacing `ID` with the returned `proposal`. Check the directory, name, cards and wire. Use `weave approve ID --yes` to grant one save. On a phone or desktop you can instead open `weave edit greeting.json`, leave the blank board untouched and choose **P → proposal → Allow → Grant**.
2. **Save.** Ask the assistant to call `weave_apply` with only `{"proposal":"ID"}`. Check `greeting.json` on disk. In the blank editor, return to the board and press **o** to load it. Weave places missing cards automatically. Creation requires a complete, valid graph and a free name. If someone else saved first, Weave preserves their file. Revoke any unused proposal, then inspect their file with `weave_workflow` or choose a different name.
3. **Preview a run.** Ask for `weave_workflow` with `{"file":"greeting.json"}`, then `weave_preview_run` with `{"file":"greeting.json","base":"BASE"}` using that result’s `base`. Check that only `hello` and `result` will run. The preview returns a new proposal ID.
4. **Run.** Review and grant this second ID locally. Ask for `weave_execute` with only `{"proposal":"RUN_PROPOSAL_ID"}`. Use `weave show RUN_ID` with the returned `run_id` to see `Hello Weave` locally.

Discard a pending proposal with `weave approve ID --revoke`. It expires one hour after issue. Weave consumes the grant before attempting the save or run. Inspect the file or journal if a reply is lost.

## Choose the scope

Without `--file`, pass `file` to `weave_create`, `weave_workflow`, `weave_propose` and `weave_preview_run`. With `--history`, pass it to `weave_runs`, `weave_run` and `weave_preview_recovery` too. Omit it to use `workflow.json`. Repeat the name on each call. There is no active document shared between calls. Check the returned `file` as well as the digest. Two files with identical bytes share a digest. `weave_apply` and `weave_execute` take only a proposal ID, which already binds the file and workspace.

The `file` argument accepts a direct name ending in lowercase `.json` of at most 255 UTF-8 bytes. No leading dot or dash, slashes, backslashes or control characters are allowed. Use the spelling on disk, including case. Weave refuses subdirectories, absolute paths, symlinks, hard links and workflows over 256 KiB.

| Server arguments beyond `mcp` | Access |
| --- | --- |
| None | Check supplied text, inspect named workflows, propose and apply creations and edits, preview and execute runs. Each save and run needs local approval. |
| `--file NAME` | Restrict file operations to one direct name, even before the file exists. Other extensions are allowed here. Omit `file` from tool arguments. |
| `--read-only` | Check supplied text only. Add `--file NAME` for structural inspection and run preflight of one file. No proposals. |
| `--allow-edit` alone | Permit creation and edits. Run previews cannot issue launch proposals. |
| `--allow-run` alone | Permit run proposals and approved execution. No creation or edits. |
| `--history` | Add redacted run history and recovery previews for each named workflow in this working directory. Add `--file NAME` to limit access to one workflow. |
| `--read-only --history` | Inspect workflows and their history by name, including preflight and recovery previews. No proposals or execution. |

If you previously used `--file NAME` for inspection alone, add `--read-only`. Passing both `--allow-edit` and `--allow-run` retains the default actions. Either can be combined with `--file`. **A file restriction cannot sandbox commands.** Shells and agents use your permissions and may change other files, contact services or spend money.

## Check supplied text

Attach or paste the workflow text and ask the assistant to check it.

> Call weave_validate with this exact text, preserving duplicate keys. If the graph is valid, use weave_inspect to explain what each named input receives and which steps can change files or contact providers. Leave execution to me.

## Read the results

| Tool | Input | Result |
| --- | --- | --- |
| `weave_schema` | `{}` | The same v1 schema as `weave schema`. |
| `weave_validate` | `document` as original JSON text | Editable draft, complete graph and up to 32 diagnostics with repair hints. |
| `weave_inspect` | Same text, optional `offset` and `limit` | Inert trigger settings, cards in file order, expanded steps in plan order, dependencies, named sources, gates, possible effects and limits. Follow `next_offset` to get the next page. |

`draft: true` means the graph can be edited and saved. An input can still be missing. `valid: true` means the complete graph compiled. `preflight: "not_checked"` means the workflow’s runtime file checks are still pending. Use `weave validate FILE` in the intended working directory for file conflict checks. A valid plan cannot guarantee a command will succeed.

An invalid document is a tool result with `isError: true`. Read `structuredContent.diagnostics`. For example, change `claude.diff` to `claude.typo` on the wire. The diagnostic gives `unknown_input`, node `claude`, port `typo` and suggests using a declared input. Correct the receiving name to `diff`. The same result is available as a JSON text block. Unknown tools and malformed protocol messages produce JSON-RPC errors.

The server limits each line to 2 MiB, supplied document text to 256 KiB and structured results to 512 KiB. It processes one tool call at a time with a ten-second analysis budget. A page has 32 items by default and at most 64. If a result is too large, reduce the page size. A cancellation notification suppresses outstanding replies and a subsequent call may briefly report `busy`.

[Protocol and client research](mcp-research.md) covers the tested `2026-07-28` request metadata and `2025-11-25` and `2025-06-18` handshakes. [Workflow format](workflows.md) · [Phone handoff](editor.md#from-a-phone-to-an-agent-and-back)

## Propose an edit to one file

Put a disposable copy of [phone.json](../examples/phone.json) in the server’s directory. Ask the assistant to make a proposal.

> Call weave_workflow with file phone.json. Use weave_propose with the same file and the returned base. Add a Codex review of the same staged diff in parallel with Claude. Add a Pi synthesis with separate text inputs named claude and codex. Leave positions unset. Show me the added cards and every wire, then stop for local review.

`weave_workflow` returns a structural view and a `base` digest of the exact file bytes, including whitespace. It omits prompts, shell commands and literal values. To limit the server to edits on this sketch, launch `weave mcp --file phone.json --allow-edit`. In that case omit `file` and start with `weave_workflow` and an empty object or a page.

The `add_nodes` and `connect` arrays use the ordinary v1 node and edge objects. Omit unused arrays or supply `[]`. See the extra two nodes and three edges in [review.json](../examples/review.json). A proposal must produce a complete, valid graph. It can finish an open input in a sketch. Weave preserves existing IDs, wires, definitions and positions. It uses the editor layout for missing positions. The file stays unchanged during preview.

For [schedules and webhooks](triggers.md), propose `add_triggers` or `update_triggers` with complete v1 trigger objects. Each update replaces its named definition in place. **Omitting input clears the event binding** and keeps the manual samples. Use `remove_triggers` with IDs. Mention each ID once across all changes. Removing a trigger leaves the cards alone. A new event input can arrive in the same proposal as its trigger.

To try this on a copy of [triggers.json](../examples/triggers.json), use the default server in that copy’s directory. Replace BASE with the digest from `weave_workflow` for `triggers.json` and call `weave_propose` with these arguments.

~~~json
{
  "file": "triggers.json",
  "base": "BASE",
  "update_triggers": [
    {"id":"weekday","kind":"schedule","cron":"45 8 * * 1-5","input":"event"}
  ],
  "remove_triggers": ["inbox"],
  "add_triggers": [{"id":"ready","kind":"webhook","input":"event"}]
}
~~~

Check `diff.added_triggers`, `diff.removed_triggers` and each `before` and `after` in `diff.updated_triggers`. Empty groups are omitted. No edit starts a listener. A foreground listener that observes any change to the file stops taking new events. A delivery already admitted keeps its original event and plan.

1. Open the selected file in the same directory with the same private state. Use `weave edit phone.json` for the review or `weave edit triggers.json` for the schedule change. Press **P** or choose **Menu → Proposals**. Match the action and ID, open it and scroll through the task settings, coordinates, wire and trigger changes. The full ID and directory are at the end. **P** refreshes the list and cancels any open confirmation.
2. Choose **Allow → Grant** for one use, or **Revoke** to discard it. Granting never applies an edit or launches a task. The operator must have a clean, current file for editor approval. An incomplete review, including one over 2 MiB, cannot be approved from the editor.
3. Ask your client to call `weave_apply` with just the `proposal` ID. After the client saves, [compare the draft with disk](editor.md#compare-a-draft-with-disk) using **O**. An older editor refuses to overwrite the replacement. Use **m** then **y** to combine compatible edits, **Space c** to keep a copy, or **o** to reload a clean board.

For a second terminal or a very large review, use `weave approve ID` to inspect the exact proposal. Grant one use with `weave approve ID --yes`, or discard it with `weave approve ID --revoke`. An MCP tool cannot grant or revoke. A revocation cannot stop an action that has already claimed the grant.

If the file changes, ask for a new `weave_workflow` base, rebase the additions, then review the new ID. As in the editor, restoring the exact original bytes restores the same base. A stale-base rejection before the grant is consumed leaves it available for that original snapshot until expiry. A spent grant stays spent even if a later save fails. Revoke a superseded proposal if you no longer want it used. Saving normalizes the whole file to Weave formatting.

Weave keeps at most 32 live proposals in private state. Each expires an hour after submission. A grant is consumed before attempting the save. A busy writer, process exit, failed sync or lost reply can leave no edit or an uncertain result. Inspect the file before authorizing anything again. A late cancellation can race a publication that already started.

The local grant limits what the MCP connection can do. An agent with independent shell access as your user could run the operator command itself or change files directly. Keep that access separate for an independent review. File selection does not sandbox a shell or provider.

## Recover a saved run

Start with the offline [recovery example](../examples/recovery.json). From the bundle root, run these commands in one terminal. For a source build set `weave` to the absolute path of [your executable](../README.md#build-from-source).

```sh
weave="$PWD/bin/weave"
work=$(mktemp -d)
cp examples/recovery.json "$work/"
cd "$work"
export WEAVE_STATE_DIR="$work/state"
"$weave" run recovery.json
```

The review command fails on purpose. Its prerequisite `reserve` has already produced a ticket. Start the server in this directory with the same state directory. The client configuration below uses absolute paths as placeholders. Substitute the actual values of `$weave`, `$work` and `$WEAVE_STATE_DIR`.

```toml
[mcp_servers.weave]
command = "/absolute/path/to/weave"
args = ["mcp", "--history"]
cwd = "/absolute/path/to/work"
env = { WEAVE_STATE_DIR = "/absolute/path/to/work/state" }
```

Ask your assistant to diagnose the run.

> Use file recovery.json on each call. Call weave_runs, then weave_run for the newest run. Explain why publish is blocked. Use weave_preview_recovery with that run_id and revision, action retry and from review. Tell me which successful result stays and which commands could run. Stop after the preview.

Expect `review` and `publish` under `execute` and `reserve` under `kept`. Use `"$weave" show ID` locally to inspect the ticket and command output. In the editor open the run, choose the failed card and preview **Retry selected**. The preview leaves the journal unchanged.

Treat `execute` as a list of candidates. The subset in `conditional` can still be skipped by routing or early loop exit. A failed or cancelled dependency can also prevent a launch. Inspect `weave_run` after execution for the actual attempts.

With `--history`, the client can see past runs for workflows named in this directory, including earlier versions of the graph. A run started elsewhere against `examples/recovery.json` has a different scope. To share just this workflow's history use `weave mcp --history --file recovery.json` and omit `file` on each call.

A run view gives the revision, status, attempts, durations, decisions, blocking steps, named sources and rollback status. It omits raw input and output, prompts, commands, file paths, stderr and failure text. Names, routing and scores can still be sensitive. History is paged newest first. Read up to 64 rows or steps at a time using `limit`, then pass `next_offset` as `offset`. Recheck the revision across pages. Inspect runs with more than 32 MiB of saved workflow and latest records locally.

### Authorize one action

Read the workflow and check the working directory, environment and programs it can launch before approving a run. Shells, compensation hooks, agents and provider decisions may affect other files, use credentials, contact services or spend money. A server launched with an inherited `WEAVE_RUN_ID` disables execution and rejects an explicit `--allow-run`. A program that controls its environment can evade that guard.

1. Use the proposal from `weave_preview_recovery` above. For a new run use `weave_preview_run` with the `base` from `weave_workflow`. A preview never starts a task. It checks the graph and filesystem preflight. Selecting a workflow does not grant its native data paths, so workflows with built-in file reads or writes need local execution.
2. Inspect the returned proposal with **P** in the editor or `"$weave" approve PROPOSAL` in the original directory and state. Confirm the exact commands, wires, prompts, scope, concurrency and timeout. For recovery, check the saved revision and what will be kept. Review previous values with `"$weave" show ID --json` locally. If satisfied, choose **Allow → Grant** or use `"$weave" approve PROPOSAL --yes`.
3. Ask the client to call `weave_execute` with only `{"proposal":"PROPOSAL"}`. This example should succeed on the second review attempt. The final output is `Approved ticket-42`. Reopen the same run with `"$weave" show ID`. Its revision advanced, and `reserve` still has one attempt.

The ticket binds the workspace, selected name, action and limits. A new run checks the exact selected bytes again at admission. Recovery binds the saved workflow, revision and retained evidence. Later edits to the selected file do not replace that saved snapshot. Retry accepts an optional step or package path in `from`. Resume continues interrupted work. Rollback freezes forward work and runs eligible compensation hooks. A successful automatic rollback still reports the failed forward request as an error. An explicit rollback reports success on completion.

### Watch or stop a call

One server has one active tool call. `--jobs` bounds parallel forward workers from 1 to 8, default 4. `--timeout` bounds approved execution from 1 to 900 seconds, default 45. Allow additional time in your client for child shutdown and journal writes. The wall budget includes preflight and is independent of progress. Each step still has its own limit.

* To receive best-effort progress, set `params._meta.progressToken` on the tool request to a string or integer. Keep the other metadata required by your protocol version. `notifications/progress` carries that token, an increasing number and a run ID or step status. No process output is streamed. The final response includes a saved run summary with a first page of steps.
* To stop work, send `notifications/cancelled` with `params.requestId` equal to the JSON-RPC request ID, preserving its type. An accepted cancellation suppresses the final reply. Bytes already sent can still arrive. A new call can report `busy` until the worker drains. A deadline returns `timed_out` after cleanup if the client stays connected. Closing stdin, losing the output reader or terminating the server requests a stop. Analysis can finish on input EOF.
* If the client stops reading, Weave limits queued output to 64 frames and 4 MiB. A queued frame waiting over five seconds or a full queue closes the connection and stops active work. A hard kill or crash can strand child processes or leave effects unrecorded. Confirm all processes are stopped before attempting repair.

A grant is spent before the journal or file change. Lost replies, cancellation and process death can leave no run, a partial result or uncertain effects. **Inspect before trying again.** An interruption does not reverse external work. Weave refuses automated recovery for unknown effects. [Reconcile locally](recovery.md) with `weave resolve` after checking what actually happened. Do not back up or restore `mcp-approvals`. The store requires a trusted owner and durable local state.

### Triggered runs

With `--history`, a matching triggered run exposes its trigger kind, ID, optional input and scheduled minute. A manual replay also reports `replay_of`. A recovery preview identifies the same origin. Summaries omit the webhook body and delivery ID. Inspect those locally with `weave show ID --inputs STEP`. Ordinary run proposals use the selected file's samples. Retry uses the archived snapshot. Starting a [foreground listener](triggers.md) requires a separate local operator command.

For a repeatable offline phone-to-desktop run, use `nix develop -c python3 -B tests/mcp_handoff.py --weave target/debug/weave` from a built source checkout. It runs isolated stand-ins for Git, Claude, Codex and Pi and compares the actual terminal, CLI, MCP and journal. Running the ordinary phone or review example directly can invoke real agents.
