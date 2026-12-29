# Media publication and recovery

Run `nix --offline develop -c ./formal/media/check --traces` from the
repository root to reproduce the controls. [Safety.cfg](Safety.cfg) checks
all properties together. TLC 2.19 generated 673 states and explored 188
distinct states. Each control isolates one property so TLC reaches the
actual loss or bad observation.

## Bounds and assumptions

[Media.tla](Media.tla) follows one committed input A, one writer, one
destination (absent or old) and a competitor publishing B. The competitor
can create or replace at any boundary. Its publication and successful
directory sync form one step. The main writer can fail, crash, retry or
race the competitor repeatedly. The search checks safety only.

Every state represents a possible reader observation. A successful
open must yield a complete image. Replacement cannot briefly remove the
old name. An open handle pins its original file. The model
assumes stable directories, private staging files, a stable source during
capture, atomic same-directory publication and durable SQLite commits.
It excludes hardware faults and outside changes to private storage.

- **Input.** The model starts after streaming. Before committing a
  descriptor, the file, its name and the media directory's own entry
  must all be durable. The model allows the three flushes in any order.
  A crash before commit discards that attempt and folds any authorised
  recapture into recovery. Unreferenced files can remain. A live descriptor
  must always yield A, even when a fresh run reads B. Forgetting drops the
  journal references before exclusive cleanup.
- **Output.** `disk` is a possible result of power loss. Before directory
  sync, either the old binding or the published name may survive.
  `allowed` independently records the last acknowledged image and later
  publications. A sync error can leave the new image visible. A crash
  before acknowledgement leaves an unknown attempt, even after sync.
  Replaying a create could report a false conflict. Replacing again could
  overwrite another writer's intervening change. Retrying an unknown
  attempt requires explicit resolution as failed and a separate retry
  decision.

## Counterexamples

| Control | TLC witness |
|---|---|
| [File](File.cfg) | Commit before syncing the private file. Power loss leaves torn bytes. |
| [Name](Name.cfg) | Skip the media directory sync. Power loss loses the file entry. |
| [Parent](Parent.cfg) | Skip the state directory sync. Power loss loses the media directory. |
| [Reuse](Reuse.cfg) | A fresh run reuses a live private name. The old descriptor yields B. |
| [Delete](Delete.cfg) | Cleanup runs before journal deletion. A live descriptor has no file. |
| [Retry](Retry.cfg) | The first copy fails. A retry reopens the edited source and stages B. |
| [Direct](Direct.cfg) | Copying directly to the destination exposes partial bytes. |
| [Gap](Gap.cfg) | Unlinking before replacement leaves a missing name. |
| [Race](Race.cfg) | A creator sees an absent path. B wins the race, then A overwrites B. |
| [Data](Data.cfg) | Publish before syncing staged output. Power loss exposes torn bytes. |
| [Directory](Directory.cfg) | Acknowledge before directory sync. Power loss loses the new name. |
| [Replay](Replay.cfg) | A survives a crash before acknowledgement. Another attempt starts without resolution. |

## Rust boundaries

[Store::finish](../../src/storage.rs) syncs the private file, keeps its
unique name, then syncs its directory and the state directory. In the
same module, `publish_with_sync` syncs a temporary file in the destination
directory before atomic create or replacement, then syncs that directory.
Its tests race creators and inject a sync failure after publication.

[Journal::forward](../../src/recovery/journal.rs) commits results and
`snapshot` maps abandoned attempts to unknown. [Recovery](../../src/recovery.rs)
blocks execution until resolution. The [ownership model](../ownership/)
checks the lock, revision and reconciliation protocol separately.
