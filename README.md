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

## Build from source

If macOS blocks the preview bundle, build from source. Extract `weave-source.tar.gz` and open a terminal in `weave/`, or use the root of a source checkout. Choose Nix with flakes enabled or Rust 1.89+ with a C compiler. Substitute the resulting path for `./bin/weave` above.

| Build command | Executable |
| --- | --- |
| `nix build` | `./result/bin/weave` |
| `cargo build --release --locked` | `./target/release/weave` |

[Editor and shortcuts](docs/editor.md#controls) · [Workflow files](docs/workflows.md) · [Recovery](docs/recovery.md) · [Engineering references and checks](docs/editor.md#engineering-references-and-checks)
