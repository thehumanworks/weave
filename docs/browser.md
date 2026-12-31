# Workflow files and saved runs

A phone user can open a project outside the launch directory, duplicate
the draft, rename that copy, delete it and still find the original run.
Browsing never changes the process working directory. Relative command and
data paths keep their existing meaning. Opening a workflow never runs it.

## File actions

Use one Files menu (`b` on the canvas, `B` in the Workflow menu) and one
dispatcher for keyboard, text and Kitty taps.
Reuse the paged menu, path field and scrollable review. At 22 × 9 every
choice must be reachable by tapping. Offer unused names for New, Duplicate
and Rename so Apply works without typing. Open offers directory navigation
including parent, absolute or relative path entry, and Recent. Show regular
files regardless of extension. Use the exact path in each action and escape
control characters in labels. Show the full path before deleting. Back is
the default. Enter alone on the confirmation must never delete.

| Action | Success | Failure before publication |
| --- | --- | --- |
| Open or Recent | Parse, check the draft, fill missing positions and fit a fresh editor. Reset selection, undo, redo and live results. | Keep the current editor. Offer to remove a stale recent. Never create a missing file. |
| New | Exclusively publish an empty workflow and switch to it. | Keep the old editor and offer another name. |
| Duplicate or Save a copy | Exclusively publish the current draft and switch to it. This also rescues a stale draft. | Preserve the source and draft, including undo. |
| Rename | Move the saved bytes intact. Keep unsaved edits, the save baseline and undo attached to the new path. Clear live results. | Keep the old path and draft. Suggest Duplicate across filesystems. |
| Delete | After confirmation unlink the saved revision and return to Files with a fresh, unpublished draft. | Keep the file and editor. A changed or missing file requires a new decision. |

Block switches and destructive actions while a run is active. New, Open,
Recent and Reload with edits require Back, Save or Discard. Save failure
stops the transition. Discard takes effect only once the destination loads.
Delete must explicitly warn when it also discards edits. Reserve create-on-
missing for explicit New and the existing startup command `weave edit FILE`.

## Commit boundaries

Extend `document::Document` with `rename_to(&mut self, path)` and
`delete(&mut self)`. Require a published original. Share the existing
regular-file, no-follow, size-limited reader and compare exact original bytes
under the same parent lock used for Save. Lock distinct parent directories
once in device/inode order, including when two spellings alias one parent.
Use exclusive rename on Linux (`renameat2`, `RENAME_NOREPLACE`) and macOS
(`renameatx_np`, `RENAME_EXCL`). Reject unsupported moves without falling
back to copy and unlink. New and Duplicate use `Document::create` and Save.

The name change is the commit point. Update the in-memory path or mark the
file absent immediately. Flush the destination directory then the source
if distinct, holding the locks. Distinguish pre-commit errors from visible
changes with a failed flush. On the latter, follow the visible result and
warn that durability is uncertain. Never replay deletion or claim durable
success. Assume cooperating writers and local filesystems with reliable
locks and flushes. An interrupted process can lose in-memory edits. A crash
before directory sync can leave an earlier namespace on restart. For a
cross-directory rename, we assume the filesystem recovers the two names
as one operation. It must restore either the old name or the new one with
the contents intact. POSIX alone gives no such crash guarantee. A filesystem
that persists each entry independently could lose both names before the
first directory flush.

## Independent indexes

Keep `recent::list()`, `recent::record(path, previous)` and
`recent::remove(path)` independent of SQLite. Store at most 32 unique
absolute paths newest first in a bounded private JSON file. Reuse the
journal's owned 0700 state-directory helper. Lock that directory only
after releasing document locks, reread the list under lock and atomically
replace it with a synced 0600 file. Reject links and unsafe ownership.
On rename replace the old entry. On delete remove it. Failed or interrupted
updates can leave stale paths. A cache failure never rolls back, blocks or
silently repeats a file operation. Headless validation and runs need no
recent list. Keep paths and history out of portable workflow JSON.

Keep `recovery::list(Some(path))` as the initial view. Include All runs
even when empty, using `recovery::list(None)` with source and run ID.
Rename and Delete never rewrite saved snapshots or journal source paths.
Before recovering a run, retain the existing plan, working directory and
revision checks. Check native outputs against the open document as well
as the original source. A renamed workflow could now occupy a former
output path. CLI history by ID remains available with either file absent.

A fresh run of an old snapshot could otherwise overwrite its renamed
workflow after the editor closes. Before a native overwrite, inspect any
existing regular file within the 8 MiB workflow bound. Reject a parseable
workflow regardless of its name, directory, history and Recent entry.
Repeat this check under the same directory lock as Save and Rename after
staging and before replacing the file. Unreadable candidates fail closed.
Shell commands can still overwrite files independently of this safeguard.

## Checks

Race stale Save, Rename and Delete against another writer. Try an occupied
destination, a dangling link, a missing recent and invalid JSON. Inject
failure before and after publication. Check the visible path and retry
base. Exercise concurrent recent writers, unavailable state and an
incompatible journal. Replay touch-only and keyboard sequences including
Back, resize during a tap, dirty discard followed by a failed Open, and
lookup by original run ID after Rename and Delete.

## Combining drafts

[Compare](editor.md#compare-a-draft-with-disk) uses the opened graph as a
common base. It compares typed values including saved JSON number spelling.
It escapes control characters. File formatting can change without a graph
change. Saving always writes the regular Weave encoding.

For each list, accept identical edits or changes from only one side. When
both sides differ, keep the original order and match cards and triggers by
ID, wires by destination input. Keep the disk additions in order, then
append unique local additions. Diverging edits to a single entry, a changed
order or a removal in that two-sided list require manual review. Loops,
definitions, schema and failure policy each move as a unit. Check the
result as a draft. Existing positions stay fixed. Place missing additions
in free space and decline new overlaps. A combined draft may still need
inputs or preflight before a run.

Review reads the current file twice more when you request and confirm a
combination. A mismatch cancels the decision. The accepted draft takes
the reviewed bytes as its save baseline. Older undo entries retain their
own graph baseline. Until compared again, these entries can be duplicated
but cannot overwrite, rename, delete or approve changes to the newer file.

Use a stable parent directory while editing. The file checks reject a
symlink at the final component. A lock on a directory does not prevent
someone else from moving or retargeting its ancestors during the operation.
