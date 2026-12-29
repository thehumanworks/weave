# Recover a workflow

Suppose Codex fails after Claude has reviewed a staged change. You fix the provider and stage another edit. **Retry Codex** to finish the original review. Codex gets the original diff. Pi gets the new Codex result and the saved Claude result. **Start a new run** to review what is staged now.

In the editor, select the failed node, press **u** or tap **Menu → Runs & recovery**, and choose the failed run. Pick **Retry selected**. Check the proposed commands, retained results and working directory. Press **y** or **Apply**. **Esc** or **Back** cancels the preview. [Try it with a local example](../README.md#retry-just-the-failed-work).

## Choose what to run

Find `ID` with `weave runs` or `weave runs review.json`. Use `weave show ID` to inspect the latest state. Return to the original working directory before execution. Keys in the table apply within the selected run’s menu.

| Goal | CLI | Key | Effect |
|---|---|---|---|
| Repair one failed or cancelled node | `weave retry ID --from codex` | **s** | Reopens that step and its blocked descendants. The editor uses the selected card. |
| Repair all failures and cancellations | `weave retry ID` | **t** | Reuses committed successes from that run. |
| Continue after an interruption | `weave resume ID` | **m** | Starts only pending work. Resolve every unknown first. |
| Repeat the entire saved graph | `weave retry ID --all` | **f** | Creates a new run ID. Repeats source reads and effects with empty results. |
| Run the edited graph | `weave run review.json` | **r** on canvas | Creates a new run. The CLI reads the file. The editor uses its current draft. |
| Undo completed work or continue a rollback | `weave rollback ID` | **b** | Runs remaining compensation hooks one at a time. |
| Inspect | `weave show ID` | **i** | Shows attempts, outputs, diagnostics and undo status. |

Use `--from package` for failed members of a package, or a qualified step name such as `--from package/review`. A successful step cannot be selectively rerun. A join with a second failed prerequisite stays blocked and names the cause. A partial repair can succeed on its branch and still leave the run failed. There are no background retries.

The graph, original working directory and earlier outputs are pinned. Environment variables, tools, files, the Git index and service state can change between attempts. To use a corrected command or prompt, edit the workflow and start a new run. The editor rejects recovery against a changed execution plan. Moving cards is fine. The CLI can still recover from the saved snapshot if the JSON changes or goes away.

## Preview before applying

```sh
weave retry ID --from codex --dry-run --json
weave retry ID --from codex --revision N --json
```

Substitute the preview’s `revision` for `N`. The editor always sends it. Another writer or a stale decision is refused. Inspect the run again before retrying. The same flags work for `resume` and `rollback`. A dry run launches no workflow process. A live owner prevents changes to that run. Different run IDs can affect the same external resource.

For scripts, `execute` lists candidate steps, subject to their inputs succeeding. The `commands` map includes `kind`, `instruction` and the configured `model` when present. Check `kept`, `blocked`, `retained_failures`, `skipped`, `undo_if_failed`, `retrying_undo` and `uncompensated`. Use `weave show ID --workflow` for the complete saved graph and `weave show ID --history --json` for committed step changes. Multiple changes can share a revision. Revisions are opaque comparison tokens.

## If the runner dies

A child may keep running after its parent dies. Weave records intent before launch, then commits a terminal result after checking the output. If ownership disappears between those commits, the step is **unknown**. A crash before launch and a crash after an external effect can leave exactly the same record.

1. Run `weave show ID`. Check that the process, its children and any remote job have stopped. Inspect the external system for effects. If evidence is missing, leave the run unresolved.
2. Choose **one** decision for each unknown from the table. Use the current revision each time. This records a decision without starting a process.
3. Inspect the new state. Use `resume` for pending work, `retry` for terminal failures or `rollback` for remaining hooks. Reconcile all unknowns first.

| Evidence | Decision |
|---|---|
| Forward step succeeded and you have its exact stdout | `weave resolve ID STEP --revision N --output FILE` |
| Interrupted attempt failed | `weave resolve ID STEP --revision N --failed` |
| An interrupted or failed hook completed its effect | `weave resolve ID STEP --revision N --undone` |

Supply the expanded step ID without a `rollback:` prefix. The normal UTF-8, size and output type checks apply. The editor’s **x** action asks you to type `failed` or `undone` where applicable. Supply successful forward output through the CLI.

## Undo effects deliberately

The default `"on_failure": "keep"` leaves successful steps available for retry. Each primitive can supply a `compensate` shell command, even when the forward step calls an agent. The [example](../examples/recovery.json) simulates releasing a reservation.

```json
{
  "kind": "shell",
  "command": "printf 'ticket-42'",
  "compensate": "printf 'Released '; cat"
}
```

Set the hook with **e b**. Set `"on_failure": "rollback"` at the workflow root or toggle it with **Space b**. A new forward failure triggers automatic rollback after the workers finish, if a successful step has a hook. A retained failure, an operator decision or stopping an invocation does not trigger it. After a crash, resume counts only new failures. Manual rollback is also available after success or cancellation, or to abandon unstarted work after resolving unknowns.

- Rollback freezes forward work for this run. Use `retry --all` to start over under a new ID. Successful steps without hooks stay in effect. A rollback preview lists them.
- Weave runs hooks in reverse dependency order, including dependencies through packages and steps without hooks. Each hook receives the step’s exact successful stdout on stdin and inherits its timeout. Read the input completely. A hook that needs none of it can start with `cat >/dev/null &&` before the actual command. Closing stdin early can produce an error even after the effect happened.
- A failed or uncertain hook stops rollback. Check the effect before repeating it. Run `rollback` again to retry a failed hook and continue. Use `resolve --undone` for a verified effect. Confirmed hooks stay complete.
- `status: rolled_back` means all applicable hooks completed. The report keeps the original records, separate `rollback` records and `success: false`. A completed manual rollback exits 0. A failed forward run still exits 1 if automatic rollback succeeds.

**External effects can occur more than once.** Failed, timed-out or cancelled commands can leave changes even when they never publish a value. These steps have no successful output to compensate. Inspect and repair partial effects before retrying. A workflow cannot recall a prompt sent to a provider or automatically refund a charge.

For services that support idempotency, use `WEAVE_EFFECT_ID` as the request key. It stays stable for a given run, expanded step and phase. A fresh run gets new keys. Each process also sees `WEAVE_STEP_ID`, `WEAVE_PHASE` (`forward` or `rollback`) and `WEAVE_ATTEMPT` (starts at 1 per phase). Only saved runs set `WEAVE_RUN_ID` and `WEAVE_EFFECT_ID`. A key alone does nothing unless the recipient deduplicates requests.

## Where data lives

- The JSON is the portable source. [Saving](workflows.md#edit-without-losing-work) syncs a temporary file, publishes it atomically and syncs the parent directory. Use cooperating writers and local storage that honours locks and flushes.
- A separate transaction creates a run with a complete validated snapshot and initial step records. Each start commits before dispatch. Each completion and the resulting blocked steps commit together before downstream work. A storage error stops dispatch. Check `runs` and `show` before repeating anything. [The design note](recovery-design.md) explains the durability assumptions and measured alternatives.
- By default `weave.sqlite3` is under `$XDG_STATE_HOME/weave` when that variable is absolute, otherwise `$HOME/.local/state/weave`. Set `WEAVE_STATE_DIR` to a private, stable local directory to override it. The directory must be owned by you with mode 0700 and the database 0600. Use the same host and state directory to continue a run. A copied JSON file carries no history. The original working directory is checked by canonical path and device/inode.
- History is **plaintext** and can contain secrets, diffs, unsaved drafts, prompts, results and diagnostic logs. There is no automatic expiry. Use `weave run FILE --ephemeral` to skip history and recovery. This requires the default keep policy. External programs may maintain their own histories.
- `weave forget ID --revision N` removes an inactive run and its events after unknowns are resolved. It leaves a small lock file to avoid races. It cannot erase all traces from disk, backups or providers. For backups use SQLite’s backup interface, or stop all users before copying the state directory including sidecar files. Keep the database on local storage.

### Upgrading from 0.1

Existing version 1 files work without conversion. Old readers reject new rollback fields. Earlier runs had no persistent history. Version 0.2 saves by default. Unsupported database formats are rejected. Rust callers of `Plan::run` now handle `Result<Report>` and use `recovery::start` for saved runs.
