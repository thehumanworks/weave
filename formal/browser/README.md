# Workflow file operations

Rename must move the saved revision while keeping unsaved edits in the
editor. Delete must check that revision again after confirmation. A failed
directory flush can leave either operation visible.

Run `nix --offline develop -c ./formal/browser/check` from the repository
root. Add `--traces` for the counterexamples. The checker uses a temporary
directory and accepts `--update` without producing a fixture.

| TLC 2.19 run | Generated | Distinct |
|---|---:|---:|
| [Browser safety](Safety.cfg) | 102,920 | 7,210 |
| [Namespace recovery](Crash.cfg) | 229 | 64 |

## Browser and conflicts

[Browser.tla](Browser.tla) follows one modal editor and a competing writer
over two paths. Each path holds one of three valid byte strings, an invalid
file, or nothing. Identical bytes count as the same revision even if the
name briefly disappeared. The editor starts with a saved workflow or a
blank unpublished draft. Edits, switches, conflicts and retries can repeat.

* The editor freezes the selected path, original bytes and draft during a
  prompt. Delete always requires explicit confirmation. Open and New require
  consent to discard edits. Save then switch is a sequence of operations.
  Cancellation, invalid input and prepublication errors keep the editor intact.
* `Compare` takes the relevant parent locks and checks the original bytes
  for Save, Rename and Delete. The peer can change either unlocked path,
  including during review. Rename, Copy and New require an absent target
  at publication. Copy can save a stale draft without touching the source.
* `Publish` commits the visible change and updates the editor. Rename carries
  the draft and comparison base to the new name. Delete leaves a blank
  unpublished draft. Returning a flush warning preserves this visible state.

The two locks abstract stable, distinct parents and cooperating writers.
A shared parent excludes more peer actions. The model treats acquisition
as one step and assumes a consistent order. It does not check lock progress,
path resolution, input gestures, undo history or the recent list.

## Interruption and recovery

[Namespace.tla](Namespace.tla) tracks one already synced file under either
name or absent. A publication changes the name, deletes the file, or creates
one after deletion. The [save model](../save/README.md) covers writing and
syncing the bytes. The namespace model focuses on the harder two-parent
rename, with a power cut possible between directory syncs.

`disk` is one possible recovered namespace. A publication can persist or
leave the previous durable state. Only the last required flush earns a
durability guarantee. Process exit or an error can release the locks
without acknowledging the change. `allowed` independently tracks the last
acknowledged binding and subsequent publications. After power loss the
recovered state must belong to that set and contain at most one name.

This requires a local filesystem that honors flushes and recovers related
name changes in order, with a rename surviving as a whole or rolling back
as a whole. Atomic visibility alone does not provide that guarantee. The
model makes no promise about unsaved memory after interruption. These two
bounded checks exercise the protocol separately. They do not simulate
Rust execution or a specific filesystem.

## Negative controls

The [checker](check) runs each mutation separately and requires the expected
TLC exit code and violated property.

| Mutation | Counterexample |
|---|---|
| `enter` | Default Enter proceeds with Delete without explicit confirmation. |
| `stale` | A peer changes the reviewed file. Delete removes the newer bytes. |
| `unlock` | A peer replaces the source between comparison and Rename. |
| `replace` | Rename takes an occupied destination, even one with identical bytes. |
| `discard` | Failed Open of invalid JSON loses the previous draft. |
| `dirty` | Rename reloads the saved bytes over unsaved edits. |
| `copy` | Copy reads the peer's revision instead of saving the draft. |
| `revert` | A flush warning points the editor back at the vanished source. |
| `split` | The source removal persists alone. Power loss leaves neither name. |
| `early` | Delete reports success before directory sync. Power loss restores the file. |
