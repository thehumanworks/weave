# What must survive an edit and a run

[Control flow and limits](control-flow.md), [workflow files](browser.md), [wire binding](templates.md), [native values and files](data-nodes.md) and [recovery](recovery-design.md) extend these rules with specific failure cases and checks.

Start on a small tap-only terminal. Place **diff** and **review**, wire the staged diff to the reviewer and save. A second writer adds **check** on the same diff and **synthesis** on both reviews, omitting coordinates. Open on a wide terminal, move a card, save again and run. Both orders must give synthesis the same two named inputs, exactly once. Run again. This time one reviewer prints a plausible answer and exits unsuccessfully. Synthesis must never launch, even if the successful review from the last run is still visible.

[Durable recovery](recovery-design.md) extends this initial scenario with
attempts, retries, an interrupted owner and optional rollback. A fresh run
starts empty. An explicit retry is another attempt in the same saved run.

## Safety

| Property | A way it breaks | Enforcement point | Check |
|---|---|---|---|
| The document owns identity, configuration, wiring and world positions. | Resizing to a phone rewrites positions or saving drops an unfamiliar option. | Strict versioned reader and writer, reject unsupported fields. Fill only absent positions, independently of the viewport. | Generate edit and reload sequences. Compare the entire document and check the original subset after an external extension. |
| Moving, panning and rendering cannot change execution. | Port identity or join order is inferred from screen order. | Use stable names for bindings. Exclude geometry and view state from the executable plan. | Compare plans after arbitrary moves, renderer changes and narrow/wide resize. |
| A stale or failed pre-publication save leaves the last file intact. Only confirm a save after syncing the directory. | A phone still holding the old graph overwrites the agent's extension. | Compare original bytes under the directory lock. Sync a temporary file and publish atomically. A failed directory flush leaves the new comparison base visible and retriable. | Race stale saves and try malformed files and failed writes. External writers must cooperate for an atomic compare and replace. |
| No subprocess before whole-graph validation. Each required input has exactly one compatible source. | A bad port, cycle or invalid nested graph is discovered after a root has run. | Resolve every definition, binding, type and dependency before any launch. Allow fan-out. | An independent root writes a sentinel. It must never appear for invalid workflows. |
| A node starts at most once per attempt and only on complete, successful inputs from this run. | Two completions race, stdout arrives before a failed exit, or the last run fills a missing slot. | One authoritative run state per immutable plan invocation. Only a successful terminal outcome publishes a value. Bind by name, never by completion order. | Explore both orders, failures and reruns in a finite model. Compare implementation transitions and observe real process launches and input bytes. |
| Data stays data. | A review contains quotes, command substitutions, terminal escapes or a leading option. | Keep input separate from command source and options, sanitise display, bound capture and fail explicitly on lost results. | Pipe hostile text, multibyte chunks, large output and simultaneous stderr through real tools. |
| A gesture targets the visible object exactly once. | A tap ends as a drag or a resize leaves an old hit box active. | Share geometry between drawing and hit testing. Distinguish tap, drag and cancellation, keep keyboard routes to the same edits. | Replay isolated taps, drags and keys on narrow and desktop terminals, with and without graphics replies. |

## Progress and assumptions

For an unconditional finite acyclic graph, a pending node with a failed, cancelled or blocked prerequisite must become **blocked** with a cause, even while another prerequisite is unfinished. Propagate this through descendants. Independent ready nodes eventually run while capacity is available. Each invocation eventually terminates, including failure and cancellation. No success is required for progress.

Assume fair scheduling and delivery of process outcomes, a functioning OS that can start, time out or reap processes, and finite work or enforced deadlines. A child can fill both pipes, ignore input or leave descriptors open in descendants. Drain concurrently and bound the wait. Check a join with a failed and a slow branch, chained skips, timeouts and cancellation. Check temporal properties separately from safety. A bounded state search cannot establish OS behaviour or arbitrary graph sizes.

## Editor recovery review

* A preview describes the exact saved results the operator inspected. Check the run ID, revision and a fingerprint of the summary (including directory identity), workflow, ordered forward records and rollback records. Ignore display-only pending undo placeholders. Check on preview, then claim and compare again before changing a record, dispatching a fresh run or accepting a typed reconciliation. A refusal must leave the saved state untouched.
* The editor consumes a reviewed action on dispatch. A repeat tap on Apply must land away from Run, Stop and Save. Opening and confirming an independent **Fresh** decision can deliberately start another run.
* Assume cooperating writers, stable storage while a claim is held, working locks and eventual OS and process progress. The fingerprint is an in-memory comparison of current records. It cannot attest to external effects or distinguish identical copies. Media still requires separate byte checks. The direct CLI revision guard assumes a continuous journal.

See [review decisions](recovery-review-research.md), [the bounded model](../formal/review/README.md) and `tests/recovery_evidence.py` for the stopped-restore regression and the limits of each check.

## Local MCP requests

* The default server accepts workflow names in its working directory. Restrict access with `--file NAME`. Reject subdirectories, aliases and links. The text tools never open a workflow or start a task. `--read-only` alone exposes just those tools. Browsing history requires `--history` and matches the selected name and original working directory on each call. Native data files require local execution. A shell or provider can reach beyond the selected file.
* Bind creation to an absent name, the workspace and the exact proposed document. Recheck absence and publish without replacing a competing file, even after approval. Edits require a matching base. Apply and execute accept only the proposal ID, with the destination fixed by that proposal. Recheck the server's scope before claiming the grant.
* Local [proposal review](../formal/mcp/review/README.md) binds the ticket identity, contents and state, independent of row order. Check the actual file name including case on a folding volume. Recheck after the store lock. A dirty or outdated editor, failed refresh, resize, repeat tap or incomplete review cannot newly allow work. Report a successful change even if a subsequent list refresh fails. A later change to the file or history can invalidate a grant before use.
* An operator grants one exact action in the same working directory and private state. Check the workflow base again at admission, or the saved run ID, revision, workflow and latest evidence under the run lock. Serialize consumption and sync removal before dispatch. Any refusal after consumption or a lost reply can spend the grant without delivering a result. Never infer that an external effect ran exactly once.
* Reject copied grants and stale snapshots. A different journal can have the same run ID and revision. Retained values, rollback evidence and statuses must still match. Assume trusted same-user state, a functioning local clock, independent operating system randomness, cooperating writers, stable directory identities and durable filesystem sync. A filesystem rollback can restore the same identities and bytes. Never restore the approval store.
* One worker holds the slot until its completion is drained. Check cancellation after waiting for the journal writer and before the first commit. Keep recording outcomes of an admitted operation even after a stop. The first visible commit can race cancellation after the final check. Progress is optional and never carries output. Ignore late cancellation for another request. A deadline produces a timeout result unless cancellation or disconnection intervenes.
* Bound lines, document bytes, result pages, queued output and concurrency as in the [operator guide](mcp.md). Finite progress assumes the OS, storage, child cleanup and scheduler eventually advance. A hard kill can leave an orphan and unknown effects. Review and reconcile locally before repair.

The [approval](../formal/mcp/README.md), [creation](../formal/mcp/create/README.md) and [lifecycle](../formal/mcp/lifecycle/README.md) models use finite abstractions and transition oracles. The `tests/mcp_*.py` subprocess checks cover competing first saves, real pipe pressure, SQLite waits, copied state, stale saves, abrupt owner loss and retained branch inputs on retry. They exercise separate boundaries from the abstract models.

## Foreground schedules and webhooks

* Graph loading, saving, calendar preview and consent preview cannot admit a delivery. Approval names the exact workspace and source, journal path, file bytes, trigger and limits. Each admission rechecks that selection and the session's journal identity after any wait for SQLite. A changed selection ends admission. A committed worker keeps its immutable snapshot.
* A [local confirmation](../formal/triggers/consent/README.md) belongs to one invocation with one immutable selection. The prompt and reply use the foreground controlling terminal. Only an exact answer can advance to the separate bearer pipe, bind or journal selection. Startup shares a 120-second budget with the question and rechecks after each wait. The public challenge assumes a trusted terminal and operator. It cannot establish identity or prevent a race after the last observation.
* The writer commits the delivery receipt, origin, validated effective workflow and pending run together. Receipt lookup precedes occupancy. Duplicate bytes under the same key return the original run ID, including after forget. Conflicting bytes cannot dispatch. The journal bounds receipts to 100,000 per source. Manual replay retains provenance and creates no delivery receipt.
* At most one trigger-origin run per workspace and source is running, rolling back or interrupted. The writer guards reentry from a settled state, including a first rollback intent, a retried hook and a confirmed failed undo leaving earlier hooks. Ordinary manual sample runs are independent.
* Initialize the UTC clock and the ready dates from one reading after journal selection. Observe increasing minutes only. Consume a slot even if busy. Admit only if the writer still sees that exact minute. There is no catch-up, queue or guarantee of delivery. Admission counts newly committed runs toward the session cap. A lost reply cannot refund that cap.
* Cancellation asks running work to stop. It cannot retract an effect. Progress assumes the process gets CPU time, local filesystem and SQLite operations return, and terminated children can be reaped. Timeouts, signals or owner death can leave unknown outcomes. Stable local storage, compatible writers and the same workspace identity are required. Unobserved replacements, in-place database restores and unrelated task effects are outside these guarantees.

* [Activity](../formal/triggers/activity/README.md) reads the local journal without creating it. It finds the blocker independently of the ten visible recent entries, including an interrupted replay or rollback. Recheck the selected ID, workspace, revision and owner before opening it. Journal evidence cannot establish that a listener is armed.
* [Listener feedback](../formal/triggers/feedback/README.md) counts four authenticated decisions in memory. Attempt the HTTP reply before displaying the outcome. A blocked notice may be skipped before its first byte. Preserve a partial line in order. Bound queued output to 64 lines or 4 MiB and check a five-second deadline while flushing. A failed reader with pending bytes ends the session without a second diagnostic on the same stream.
* Check for a lost reader in the foreground loop and again after a writer wait. A disconnect after the last poll can still race commit or launch. Progress relies on the OS reporting a hangup, successful nonblocking operation and returning filesystem calls. Ordinary files and terminals that cannot be reopened nonblocking may still stall on a write.

See [operator limits](triggers.md), [approval and receipts](../formal/triggers/README.md), [clock](../formal/triggers/README-clock.md) and [recovery](../formal/triggers/README-repair.md).

## Draft and run controls

* A starter edits a blank document once. It preserves the original conflict base, undo history and schema. It cannot save, start a listener or launch a task.
* A file selection, path Apply or Quit must not become Save or Discard on one repeated tap at the same terminal cell. Confirmation starts on Back and disarms before fallible file operations. A failed destination load leaves the draft in the editor.
* Run becomes View through worker completion until inspection. Stop has a separate target. A press released over a different action, after leaving the target or after resize must not dispatch a changed action.
* Changing terminal dimensions pauses an open draft, delete or recovery decision. Reviewing again restores the original selection without confirming it. Bracketed paste clears a held button before applying any field change.
* The [touch model](../formal/touch/README.md) checks particular one-repeat sequences at fixed sizes and held gestures. It assumes the terminal delivers ordered events. It stops at UI actions. PTY checks separately exercise the real editor, saved files, local child counters and journal results. The keyboard, subsequent deliberate runs and external effects have separate semantics.
* The [resize model](../formal/resize/README.md) includes two dimension changes, even a return to the original geometry. Rearming requires a new selection outside the old danger cells. The test oracle and `tests/resize_safety.py` check cancellation, the restored decision and the first actual dispatch separately.
* The [reflow model](../formal/reflow/README.md) guards the latest down and up coordinates across observed size changes. A press elsewhere, a key or a paste starts a new interaction. It cannot cover a resize and restore wholly between observations, nor a repeat delivered on a different cell.
* The [decision model](../formal/decisions/README.md) checks the end of a bracketed paste and the key that switches documents. Discard the entire payload above 4 MiB. Any completed paste ends a held action. A held Save or Discard must not apply again immediately in the newly opened file.

### Draft comparison

A comparison grants no capability and never writes the source. Require
the reviewed file bytes and the same in-memory draft at request and at
confirmation. A later save checks the reviewed bytes under the normal
document lock. Undo to an earlier branch must never adopt the newer base
implicitly, even if the graphs are equal. Keep earlier bases within the
existing bounded history. See [the combination model](../formal/combine/README.md),
[typed cases](../src/document/combine/tests.rs) and
[real terminal tests](../tests/draft_review.py).
