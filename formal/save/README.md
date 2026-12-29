# Workflow JSON saves

A directory sync error can leave **new bytes visible**. The editor must
keep those bytes as its comparison base. It can then retry immediately,
and it still detects a different edit published in the meantime.

Run `nix --offline develop -c ./formal/save/check` from the repository root.
Use `--traces` for counterexamples. `--update` runs the same checks because
there is no generated fixture. TLC 2.19 generated 1,312 states and explored
380 distinct states in [Safety.cfg](Safety.cfg).

## What the model checks

[Save.tla](Save.tla) follows two cooperating editors of one path. Both
start from the same bytes or an absent destination. Each writes one fixed
byte string, A or B. Reloads, retries and crashes can repeat. Equal bytes
are indistinguishable, including a change away and back.

The parent lock covers byte comparison, writing and syncing a temporary
file, atomic publication and directory sync. A conflict leaves state
unchanged. Readers can reload during the save. Power loss can occur
between any steps, including after directory sync but before success
returns. Both editors then reopen the recovered path.

`disk` tracks one possible crash outcome. Each rename can preserve that
outcome or persist the replacement. Successful directory sync forces
the latest name to persist. Independently, `allowed` records the last
acknowledged bytes and any later publications, including ones whose sync
failed. Recovery must expose a complete image from this set. A later
publication can survive even if its caller never received success.

| Control | Counterexample |
|---|---|
| [Stale](Stale.cfg) | A publishes and directory sync fails. B holds the lock but skips comparison, overwriting A from an old draft. |
| [Race](Race.cfg) | A and B both compare against the old file before either publishes. Without the lock both replace it. |
| [File](File.cfg) | A publishes without syncing the temporary file. Power loss exposes incomplete bytes. |
| [Directory](Directory.cfg) | A syncs the file and reports success after rename. Power loss restores the old name binding. |
| [Retry](Retry.cfg) | A waits for sync success to advance its comparison base. After a directory sync error A still expects the old file and would reject its own retry. |

## Assumptions and Rust coverage

The model assumes a stable directory, a shared advisory lock, atomic
same-directory publication and a filesystem that honours both flushes.
An unsynced file can recover with torn data. A failed directory sync
leaves persistence uncertain. Hardware faults, writers ignoring the lock,
permission changes and temporary file cleanup are outside the model.
There is no progress claim under repeated failures.

[Document::save_with_sync and its unit test](../../src/document.rs) inject
errors before and after publication, check the lock during directory sync
and retry the visible revision. [Document tests](../../tests/document.rs)
race eight writers, hold the old file open across replacement and check
byte-level conflicts. These exercise the Rust implementation without
simulating a machine losing power.
