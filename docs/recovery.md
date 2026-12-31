# Recover a workflow

Suppose Codex fails after Claude has reviewed a staged change. You fix the provider and stage another edit. **Retry Codex** to finish the original review. Codex gets the original diff. Pi gets the new Codex result and the saved Claude result. **Start a new run** to review what is staged now.

In the editor, select the failed node, press **u** or tap **Menu → Runs & recovery**, and choose the failed run. Pick **Retry selected**. Check the proposed commands, retained results and working directory. Press **y** or **Apply**. **Esc** or **Back** cancels the preview. [Try it with a local example](../README.md#retry-just-the-failed-work).

You can also [follow a blocked result to its failed input](editor.md#retry-just-the-failed-work). In **Inspect results** press **f** for Cause, then **s** to preview the exact occurrence. When several inputs failed, choose which one to inspect. Review the remaining failures and blocked steps before applying a partial repair.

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

## Recover a delivered event

A [foreground trigger](triggers.md) can replace one JSON sample in the run snapshot. Check its source in **u → Source & run ID** or `weave show ID`. Inspect the saved named input before continuing. The CLI export `weave show ID --workflow` includes that event and may contain private data.

Retry keeps successful inputs. **Fresh run** and `retry ID --all` start another run from the archived snapshot, including the delivered event. The new origin records the prior run ID in `replay_of`. Replaying can repeat external effects. The receipt still points to the original run. Manual `run FILE` uses the sample in the file.

A triggered run that is active or interrupted occupies that source in the original workspace. Wait for it or reconcile it before retrying a different delivery, replaying one or starting rollback. This includes confirmation of a failed undo that would leave more hooks pending. `forget` removes the saved run and its event data, leaving a compact receipt to suppress redelivery. Restoring an old journal can lose that protection.

## Retry inside a loop

Inspect **u** in the editor or `weave show ID --history`. A re-opened file keeps its original node IDs. Each occurrence has its own history such as `generate/@1`, `generate/@2`. A node inside a repeated package might be `bundle/@2/review`. Try `weave retry ID --from generate/@2 --dry-run` or select Generate and choose Retry selected for the logical node. A repair retains successful earlier rounds and parallel siblings. The latest attempt counter of each occurrence survives crashes. `max_steps` sums starts across all occurrences of that logical step. Only a fresh run resets it.

An excluded branch has no value or effect. A selected feedback arm at the last permitted round retains its evidence and reports `limited`. Replaying the same final answer cannot give it another round. Start the edited workflow to raise a limit. The editor hides Retry for exhausted steps and the CLI stops suggesting it when nothing is eligible. Each successful hooked occurrence rolls back once in reverse plan order, with that occurrence's output on stdin. An unconfirmed undo always requires reconciliation.

[Decision selection, budgets and credentials](routing.md)

## Inspect saved inputs

Use `weave show ID --inputs pi` or `weave show ID --inputs pi --json`. In the editor, choose a saved run, inspect Pi and press **b**. On a phone tap **More → Saved inputs**. Check the expanded step, status, port type, source and attempt. For a loop or package use an exact ID such as `round/@2` or `heading/prefix`. The inspector’s **Input wiring** section describes the graph across all rounds.

An **available** value comes from a successful saved source on the selected arm. Even a blocked or skipped consumer can have an available input. This view describes current saved bindings, without claiming a worker or provider read them. A package gate controls readiness and delivers no value. A first counted pass can receive an **initial** value without a producer. Failed, waiting and inactive ports have no copyable value. Check **Cause** or `blocked_by` for other dependencies.

The text view quotes control characters. Copy sends the original UTF-8. In JSON, `type` distinguishes text from JSON and `value` preserves the exact string, including JSON number spellings. Media shows format and byte count without opening the original file. Keep this output private. MCP only reports statuses and sources.

## Preview before applying

**May run** includes the steps that are still conditional. A routing decision can skip a branch or end a loop before its final round. In a JSON preview, `conditional` lists these candidates from `execute` when present. Other pending work can still be blocked by a failure or interrupted. **Skipped** identifies already excluded branches. A rollback preview uses **Stop pending** for work it would abandon.

```sh
weave retry ID --from codex --dry-run --json
weave retry ID --from codex --revision N --json
```

Substitute the preview’s `revision` for `N`. The same flags work for `resume` and `rollback`. A dry run launches no workflow process. A live owner prevents changes to that run. Different run IDs can affect the same external resource.

The CLI’s revision check assumes one continuous journal. If you restore a backup, discard old previews and inspect again. The editor also compares the saved workflow, directory identity and latest results before showing a preview and under the run lock when you confirm. This covers **Fresh** and typed reconciliation too. If you see **Run changed**, press **u**, reopen the run and review the current results. Never replace the database or its files during a run. An identical restored snapshot cannot tell you whether an external effect already happened.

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

Supply the expanded step ID without a `rollback:` prefix. The normal size and output type checks apply. Supply raw bytes for media and UTF-8 for text or JSON. The editor’s **x** action asks you to type `failed` or `undone` where applicable. Supply successful forward output through the CLI.

For an unknown model Decision, `--output FILE` requires the full Decisions response with the model and ordered predicate answers. Weave checks the response against the saved questions, uses the saved thresholds and commits the selection without contacting the service. If the provider result cannot be confirmed, investigate the possible charge or effect first. Marking the attempt failed and explicitly retrying may issue another request. Committed decisions never require a network call during resume or repair.

For If, supply the JSON boolean matching the original input and pointer. For an agent with `output_example`, supply the resulting object. For Loop or Join, the proof must match the value recomputed from committed inputs. A mismatch leaves the run unchanged.

## Undo effects deliberately

The default `"on_failure": "keep"` leaves successful steps available for retry. Each process or writer can supply a `compensate` shell command, even when the forward step calls an agent. The [example](../examples/recovery.json) simulates releasing a reservation.

```json
{
  "kind": "shell",
  "command": "printf 'ticket-42'",
  "compensate": "printf 'Released '; cat"
}
```

Set the hook with **e b**. Set `"on_failure": "rollback"` at the workflow root or toggle it with **Space b**. A new forward failure triggers automatic rollback after the workers finish, if a successful step has a hook. A retained failure, an operator decision or stopping an invocation does not trigger it. After a crash, resume counts only new failures. Manual rollback is also available after success or cancellation, or to abandon unstarted work after resolving unknowns.

- Rollback freezes forward work for this run. Use `retry --all` to start over under a new ID. Successful steps without hooks stay in effect. A rollback preview lists them.
- Weave runs hooks in reverse dependency order, including dependencies through packages and steps without hooks. Each hook receives the step’s exact successful result on stdin and inherits its timeout. Read the input completely. A hook that needs none of it can start with `cat >/dev/null &&` before the actual command. Closing stdin early can produce an error even after the effect happened.
- A failed or uncertain hook stops rollback. Check the effect before repeating it. Run `rollback` again to retry a failed hook and continue. Use `resolve --undone` for a verified effect. Confirmed hooks stay complete.
- `status: rolled_back` means all applicable hooks completed. The report keeps the original records, separate `rollback` records and `success: false`. A completed manual rollback exits 0. A failed forward run still exits 1 if automatic rollback succeeds.

**External effects can occur more than once.** Failed, timed-out or cancelled commands can leave changes even when they never publish a value. These steps have no successful output to compensate. Inspect and repair partial effects before retrying. A workflow cannot recall a prompt sent to a provider or automatically refund a charge.

For services that support idempotency, use `WEAVE_EFFECT_ID` as the request key. It stays stable for a given run, expanded step and phase. A fresh run gets new keys. Each process also sees `WEAVE_STEP_ID`, `WEAVE_PHASE` (`forward` or `rollback`) and `WEAVE_ATTEMPT` (starts at 1 per phase). Only saved runs set `WEAVE_RUN_ID` and `WEAVE_EFFECT_ID`. A key alone does nothing unless the recipient deduplicates requests.

## Files and retries

Suppose a **File input** read `clip.mp4` and a **File output** named `copy`
failed because `exports/` was missing. Create the directory, then use
`weave retry ID --from copy`. The writer receives the first run’s bytes
even if `clip.mp4` has since changed or disappeared. To read the current
source using the saved graph, use `weave retry ID --all`. Use **r** or
`weave run FILE` for changes made to the workflow itself.

- A failed input gets another read on retry. A **successful** input stays fixed. Reopening the editor or showing an old run never opens the original file. Selective retry verifies the saved media it needs before committing any new work. If a retained file is missing or damaged, restore that snapshot or start a fresh run.
- If a writer refused an existing file, check its contents before moving it aside. Changing the path or overwrite flag in the editor requires a new run. A retry uses the old settings. No built-in undo restores the prior contents of an overwritten file. Provide a safe compensation command or keep your own backup.
- A writer makes a completed file visible with one atomic operation. Its SQLite success commit comes later. If the owner dies in between, check the destination and any surviving processes. When the effect is confirmed, use `weave resolve ID copy --revision N --output exports/clip.mp4`. Weave compares the evidence with the saved input byte for byte, keeps the original value and does no second write. Matching bytes alone cannot tell you who published the file. To report a confirmed failure, use `--failed`. A directory sync failure can leave the new file visible with uncertain durability.
- Rollback runs configured hooks. A file writer’s hook reads the bytes **written**. It has no copy of the earlier destination. Literal values, file reads and result-only outputs without hooks have no external effect to undo. Check file effects directly before repeating a failed or interrupted command.

## Where data lives

- The JSON is the portable source. [Saving](workflows.md#edit-without-losing-work) syncs a temporary file, publishes it atomically and syncs the parent directory. Use cooperating writers and local storage that honours locks and flushes.
- A separate transaction creates a run with a complete validated snapshot and initial step records. Each start commits before dispatch. Each completion and the resulting blocked steps commit together before downstream work. A storage error stops dispatch. Check `runs` and `show` before repeating anything. [The design note](recovery-design.md) explains the durability assumptions and measured alternatives.
- By default `weave.sqlite3` is under `$XDG_STATE_HOME/weave` when that variable is absolute, otherwise `$HOME/.local/state/weave`. Set `WEAVE_STATE_DIR` to a private, stable local directory to override it. The directory must be owned by you with mode 0700 and the database 0600. Use the same host and state directory to continue a run. A copied JSON file carries no history. The original working directory is checked by canonical path and device/inode.
- Each durable run that produces media owns a private `<run-id>.media` directory. The journal holds descriptors. Each distinct binary producer stores its own copy and downstream writers share it. Budget for these copies, destination files and temporary staging space. Mode 0400 and CRC32 checks help catch accidental changes. They do not authenticate a file against someone who can change your state directory. Keep the entire directory with the database when backing up a stopped instance.
- History is **plaintext** and can contain secrets, diffs, unsaved drafts, prompts, results and diagnostic logs. There is no automatic expiry. Use `weave run FILE --ephemeral` to skip history and recovery. Ephemeral media still needs temporary disk space. This requires the default keep policy. External programs may maintain their own histories.
- `weave forget ID --revision N` removes an inactive run and its events after unknowns are resolved, then deletes its private media. It leaves exported files in place. A crash or cleanup error can leave orphaned files. It leaves a small lock file to avoid races. It cannot erase all traces from disk, backups or providers. For backups use SQLite’s backup interface, or stop all users before copying the database, media and sidecar files. Keep the database on local storage.
- Exclude the `mcp-approvals` subdirectory from backups. Stop clients and discard outstanding proposals when restoring a journal. Never restore a grant. Weave checks the identity of the store and proposal file along with the retained evidence. Rolling the entire filesystem back to an earlier state can still revive a spent grant. Inspect external effects before requesting a new approval.

### Upgrading from 0.3

There is no conversion step. Weave 0.4 reads version 1 documents and the previous SQLite format. New fields are additive. Old readers reject the new primitives and fields. Avoid sharing the same state directory with an older client after creating new runs. Before a downgrade, stop every writer and back up the database with its media and SQLite sidecars. Leave out MCP approvals.

The editor now records an independent private Recent list, including paths to opened workflows. Renaming or deleting the document leaves run IDs, original paths and snapshots unchanged. Use **u a** or `weave runs` after a rename. A duplicate carries the workflow data only. `OPENAI_API_KEY` is reserved for Decisions and removed from every subprocess environment. Configure agent sign-ins and revise any command that relied on inheriting this variable.

Rust callers must handle `Skipped`, `Limited` and `Record::decision`, and supply the new optional fields on constructed nodes and agents. A skipped occurrence satisfies run completion but has no value. Check `state.value()` before using a result.

Pre-release 0.4 accepted some If configurations that now fail preflight. If the topology and evidence are sound, Weave can still display the run, export the document and compensate successful work. It refuses new forward work against an invalid input contract. Correct the field and start a new run. A development snapshot whose recorded execution violates a safety rule can still be read with `weave show ID --history`, but cannot be resumed.

### Upgrading from 0.2

Version 1 documents and the SQLite schema stay compatible. Existing braces
remain literal until you opt into a template. The older client rejects
new task kinds and template fields. Use 0.3 for runs that use these features.
Before downgrading, keep a copy of the stopped instance’s entire state directory.
The Rust API exposes media through `State::value()` and keeps `State::output()`
for text and JSON.

### Upgrading from 0.1

Existing version 1 files work without conversion. Old readers reject new rollback fields. Earlier runs had no persistent history. Version 0.2 saves by default. Unsupported database formats are rejected. Rust callers of `Plan::run` now handle `Result<Report>` and use `recovery::start` for saved runs.
