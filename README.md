# Weave

Connect shell commands and coding agents in a terminal. Run them together, inspect each result and retry a failed step without repeating successful work. Save the workflow as one JSON file you can share or edit.

**[Open the offline field guide](docs/index.html)** in your browser. Change a line of text and see how four cards turn it into a heading and a word count. You can try the preview without installing anything.

## Run your first workflow

The [local example](examples/local.json) uses standard shell tools. It needs no account or API key.

1. **Get the preview.** Download the bundle that matches your machine from the [latest release](https://github.com/thehumanworks/weave/releases/latest) and extract it. Use `weave-macos-arm64.tar.gz` for Apple silicon, `weave-linux-x86_64.tar.gz` for Intel or AMD Linux, or `weave-linux-arm64.tar.gz` for ARM64 Linux. You can also [build from source](#build-from-source).
2. **Open a UTF-8 terminal in the extracted `weave/` folder** and run this command.

   ```sh
   ./bin/weave edit examples/local.json
   ```

3. **Press r to run.** When the cards finish, press **Shift+Tab** to select **combine**, then **Enter** to inspect it. Look for `# STAGED CHANGES` and a word count of `2`. Press **Esc** to return and **q** to quit.

![The local workflow with combine selected](docs/images/local.png)

*The heading and count cards both read “staged changes”. The combine card brings their results together.*

## Start from a blank board

Run `./bin/weave edit report.json --mobile` with a new filename. Tap **Starters → Event report → Save** or press **S 1 s**. Tap **Run** to process an offline sample. **View** shows the result. **T** shows how the same cards can receive scheduled and webhook events. The file stays portable when you reopen it on desktop.

[Starters](docs/editor.md#start-with-an-example) also includes a parallel agent review. Running that workflow sends staged changes to agents and may incur charges.

## Reuse a workflow across projects

Weave saves workflows in the current directory by default. To keep a copy you can run by name from any directory, put `weave` on your PATH and use `--global`.

```sh
weave create --global demo --from examples/local.json
weave list --global
weave run --global demo --json
```

Commands and relative data paths use the directory where you run Weave. Edit the copy with `weave edit --global demo` or choose **Files → Global workflows** in the editor. [Manage local and global workflows](docs/workflows.md#local-and-global-workflows).

## Try another workflow

- **[Repeat a task](docs/editor.md#repeat-a-chain-of-tasks).** Run `./bin/weave run examples/repeat.json` to see three passes print three lines of `DRAFT`.
- **[Review staged changes](docs/editor.md#from-a-phone-to-an-agent-and-back).** Claude Code and Codex review the same Git diff. Pi combines their findings. Sign in to each CLI and check its permissions first.

**Run only workflows you trust.** Commands can change files. Agents can send code to providers and use paid quota. Weave saves code, prompts, output and diagnostics locally in plaintext. Use `./bin/weave run FILE --ephemeral` to skip [run history](docs/recovery.md#where-data-lives).

### Retry just the failed work

Run `./bin/weave run examples/recovery.json`. The review fails on purpose. Replace `ID` with the printed run ID and preview the retry.

```sh
./bin/weave retry ID --from review --dry-run
```

Check that the plan keeps `reserve` and runs `review` and `publish`. Then apply it.

```sh
./bin/weave retry ID --from review
```

Weave reuses the original ticket and prints `Approved ticket-42`. [Retry in the editor or undo work](docs/editor.md#retry-just-the-failed-work).

## Set up schedules and webhooks

Try `python3 scripts/try-trigger.py` from an extracted bundle. Review the temporary report, then type `RUN` to send one local webhook. The listener receives ticket 73 and the file keeps sample 42. For a Cargo release build add `--weave target/release/weave`.

Open `./bin/weave edit examples/triggers.json`. On a phone or desktop, choose **T** or **Menu → Triggers**, select **weekday** and **Review**. Copy the preview command or run `./bin/weave listen examples/triggers.json weekday --max-runs 1`. Saving leaves triggers idle.

To [start a foreground session](docs/triggers.md#arm-a-schedule), add `--confirm`. Check the saved file and limits, type the six digits shown and press **Enter**. Keep this terminal open. **Ctrl+C** stops the listener and requests cancellation. No background job is installed.

If a webhook returns **429**, press **A** on the board or tap **Menu → Triggers → Activity**. The [blocking run](docs/triggers.md#find-a-blocking-run) appears first, even if a different trigger started it. In another terminal in the same directory, use `./bin/weave triggers examples/triggers.json --activity`.

## Connect an assistant over MCP

Have your client launch `weave mcp` in a directory you choose. The assistant can [create a workflow from scratch](docs/mcp.md#create-and-run-a-workflow), edit one or run it. No flags or starter file required. **Each save and each run needs its own local approval.** Use `weave approve ID` to review a new file and `weave approve ID --yes` to grant one save. [Copy the client configuration](docs/mcp.md#connect-a-client).

Use `--file phone.json` to restrict the server to one name, or `weave mcp --read-only` to check supplied text only. By default the assistant can inspect the structure of workflows by name in the server’s working directory.

Open `weave edit phone.json` in the same directory. On a phone or desktop, press **P** or choose **Menu → Proposals**. Check the change and select **Allow → Grant** for one use. The client can then save it. Press **O** to [compare your draft with disk](docs/editor.md#compare-a-draft-with-disk). Reload a clean board with **o**. If you both made changes, **Combine** can keep compatible edits in one draft.

To [diagnose a failed run](docs/mcp.md#recover-a-saved-run), follow the linked example to run a fresh copy and start `weave mcp --history` in the same directory. The assistant can explain what blocked the next step and what a retry would keep. Only approve trusted workflows. Shells and agents use your permissions.

## Build from source

If macOS blocks the preview bundle, build from source. Extract `weave-source.tar.gz` and open a terminal in `weave/`, or use the root of a source checkout. Choose Nix with flakes enabled or Rust 1.89+ with a C compiler. Substitute the resulting path for `./bin/weave` above.

| Build command | Executable |
| --- | --- |
| `nix build` | `./result/bin/weave` |
| `cargo build --release --locked` | `./target/release/weave` |
| `nix develop -c cargo build --locked` | `./target/debug/weave` |

[Editor and shortcuts](docs/editor.md#controls) · [Workflow files](docs/workflows.md) · [Recovery](docs/recovery.md) · [Engineering references and checks](docs/editor.md#engineering-references-and-checks)
