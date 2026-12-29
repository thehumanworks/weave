# Durable runs and recovery

## What must survive?

On Monday the phone saves a graph. On Tuesday an agent adds Codex and Pi. A run
captures Tuesday's graph and staged diff. Claude succeeds, Codex fails and the
index changes. Retrying Codex must give Pi two reviews of **Tuesday's same
bytes**. Running the file again must read today's index. If the host dies after
a command writes something but before it reports success, there may be no way
to tell from our disk whether it ran. In a local kill test the shell kept
writing after Weave died. Even exit zero plus malformed JSON can leave a file
behind and a failed node.

## Which store owns what?

Keep the versioned JSON graph as the editable source. It is reviewable in Git,
travels between machines and admits direct schema-aware edits. A SQLite-only
document would need a second import/export workflow. A change to the file does
not have to commit atomically with a run. At creation, store an immutable
snapshot of the exact validated graph (including any unsaved edits), working
directory and source identity **in the same transaction as the new run**.
Compile the snapshot on recovery. Pin its execution contract with the journal
schema version. Never silently switch a saved run to an edited plan. Tools,
credentials, filesystem content and the environment can still change.

Use one local database per user with [rusqlite transactions](https://docs.rs/rusqlite/latest/rusqlite/struct.Transaction.html)
and bundled SQLite. Store a small run header and append per-step changes.
Keep transaction boundaries visible in the synchronous scheduler, with explicit
commit and rollback on drop. [WAL](https://sqlite.org/wal.html) permits live
readers. Use [synchronous FULL](https://sqlite.org/pragma.html#pragma_synchronous)
and [fullfsync](https://sqlite.org/pragma.html#pragma_fullfsync) on every
connection. Expect local storage with working locks, barriers and honest flushes.
No shared network database. No transaction spans a child process.

We compared the following alternatives.

* Rewriting one JSON checkpoint at each of 256 one-MiB completions writes
  32.125 GiB of accumulated outputs alone. Per-step files or JSON Lines need a
  commit protocol for correlated updates, partial tails, history and readers.
* In a [reproducible storage trial](../benchmarks/storage/README.md) redb 4.1
  was competitive on writes and avoids a C compiler. With a writer open a
  second reader could only open SQLite. At 64 steps SQLite used 4,144 KiB
  closed versus 14,468 KiB and verified after reopening in 2.63 vs 21.31 ms.
  The stronger macOS flush cost real time. We accept it for committed intents.
* Raw C bindings would duplicate resource management. [SQLx](https://docs.rs/sqlx/latest/sqlx/struct.SqliteConnection.html)
  fits an async application. Here a single scheduler thread owns the connection.
  [Cloacina](https://github.com/colliery-io/cloacina) supplies its own scheduler
  and retry semantics. [DBOS for Rust](https://docs.dbos.dev/rust/integrating-dbos)
  requires Postgres and [step replay](https://docs.dbos.dev/rust/tutorials/step-tutorial)
  expects retry-safe work. Neither removes the need to handle an orphaned shell.
  Retain one validated DAG and one scheduler for CLI and editor.

## Safety contract

| Invariant | Failure case | Enforcement | Check |
|---|---|---|---|
| A saved graph is complete. Acknowledgement follows publication and directory sync. | Crash between rename and a durable directory entry, or stale editor. | Locked byte comparison, synced same-directory temporary file, atomic publication, sync parent. Distinguish publication from confirmation. | File races and injected failures on both sides of publication. |
| Only one owner changes a run. An old decision cannot apply to a later attempt. | Two terminals retry, or an old confirmation returns while the same node is uncertain again. | Per-run OS lock held through final commit, revision check under lock, claim before execution. | Ownership model, competing processes, stale revisions. |
| Each launch has committed intent. Only committed, validated successes unblock work. | Disk full before launch or after a command writes. | Short transactions for intent and for result plus blocked descendants. Stop dispatch on journal failure. Chunks are provisional. | Ownership and diamond models, abort writes, kill between effects and completion. |
| No automatic replay across an ambiguous effect. | Owner dies, child lives. Undo may have run too. | Expose orphaned intents as unknown. Freeze until operator verifies quiescence and resolves each attempt. Validate supplied output. | Ownership model, real orphan and interrupted undo. |
| A join sees only outputs from this run and plan. | Fresh run inherits a review, or a scoped retry strands a join whose other parent failed. | Fresh ID starts empty. Same-run retry resets failed or cancelled roots and blocked descendants through compiled dependencies, immediately closes remaining failures. Successes stay immutable. | Retry and diamond models, compare Rust decisions with TLC, real changed index and package gates. |
| Undo is explicit, serial and ordered. | Remove producer before compensating consumer, repeat an undo, or retry a compensated run. | Opt-in shell hooks receive recorded successful stdout on stdin. Freeze forward execution at rollback start. Traverse reverse topological order, skip confirmed undos, halt at failure or uncertainty. Expose successes without hooks. | Compensation model and Rust order comparison, subprocess trace and interrupted hook. |
| The journal is private, versioned and optional. | A diff leaks into Git, or an incompatible database is overwritten. | Private state directory, reject unknown formats, explicit deletion and ephemeral execution. | Permissions, future schema and no-store tests. |

## Progress and operator decisions

Assume a finite validated DAG, fair scheduler, working storage, terminating
observers, bounded children or effective timeout and process-group cleanup.
Within an invocation independent branches may finish. Failure closes dependent
work in the same transition. After a crash, progress requires a new invocation.
No timer can establish that an orphan is gone. With reliable operator evidence,
resolve a missing result as failed or supply its exact output, or confirm an
undo. Resume unstarted work, retry failed work (all or one branch), or start
over as a new run. A decision that changes external effects must be deliberate.

Default to keeping results for repair. Allow automatic compensation only on
explicit opt-in after ordinary failure and quiescence. Stop on cancellation.
A manual rollback can also undo a successful run. After a failed hook, request
rollback again to retry that hook and continue. A fresh run is always a new set
of effects. A stable per-run, per-step, per-direction identifier lets cooperating
commands deduplicate attempts. Database rollback covers journal writes only.
Missing hooks, partial effects of failed commands, and side effects at external
services require application-specific repair. No exactly-once guarantee.
