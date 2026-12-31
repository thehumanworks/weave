# Reviewing a file changed under an open draft

Reviewed 2026-12-31. Can a phone user review an agent's saved edit while
keeping their own unsaved changes?

## Before comparison

I opened copies of [phone.json](../examples/phone.json) with isolated
state on the debug build at `15dcbe9` plus pending editor, MCP and listener
changes. The [stdio client](../tests/mcp_edit.py) proposed Codex and Pi
from [review.json](../examples/review.json) and a `monday` schedule
with `0 9 * * 1`. I approved it in the CLI, changed **On failure** to
rollback in the editor, then let the client apply its ticket.

Save refused the stale write. At 22×9 the message ended at
`save conflict: file c`. At 38×20 it ended just before the advice to
reload. **Reload** offered Save, Discard and Back without showing the
changes. In separate clean-buffer trials at all three widths, **P** showed
no proposals after application. **o** immediately replaced the view.

From the board after declining Reload, I counted taps including menu
paging. I used **Menu → Files → Duplicate → Apply** to create `copy.json`,
**Menu → Files → Open** to browse back to `phone.json`, then
**Menu → Triggers → monday → Review**. The browser listed both files and
one state directory.

| Layout | Preserve draft | Reopen original | See next date | Total |
| --- | ---: | ---: | ---: | ---: |
| Flow 22×9 | 6 | 7 | 5 | 18 |
| Flow 38×20 | 4 | 4 | 4 | 12 |
| Canvas 124×35 | 4 | 4 | 4 | 12 |

The keyboard route took 11 actions at each size. I used **b c Enter**,
**b o p**, one filename paste, **Enter**, then **T 1 r**. In all twelve
local PTY trials with text or simulated Kitty, the two-card copy held the
rollback policy. The four-card original retained the exact applied bytes.
No run database appeared. Counts end at a trigger preview, before inspecting
individual cards and wires. Physical phones and SSH latency remain unmeasured.

## Decisions

* [Neovim's timestamp handling](https://neovim.io/doc/user/editing/#timestamp)
  and [file reader](https://github.com/neovim/neovim/blob/master/src/nvim/fileio.c#L2966-L2979)
  reserve automatic reload for an unchanged buffer. Offer an explicit
  comparison that preserves the draft and undo history. A clean workflow
  can gain commands or triggers too.
* [VS Code's saved-file comparison](https://code.visualstudio.com/docs/editing/codebasics#_compare-files)
  and [stale-save handler](https://github.com/microsoft/vscode/blob/main/src/vs/workbench/contrib/files/browser/editors/textFileSaveErrorHandler.ts#L225-L234)
  let users inspect a save conflict. Put that action on the first line.
  Compare **Draft** and **Disk** with the opened graph, one section at
  a time on narrow terminals. Surface policy,
  task, binding and schedule changes even if all card IDs stayed the same.
* Trust [the document's original bytes](../src/document.rs) when checking
  freshness. In two further 22×9 trials I preserved inode, length and
  modification time. Changing one whitespace byte or replacing a word in
  a prompt still blocked saving. Identical bytes allowed saving. A change
  in formatting can leave the parsed graph unchanged. Label that distinction,
  recheck before acting and offer a copy when comparison fails. A changed
  file alone cannot identify its author or prove a listener is active.

## Result

After a stale save, one tap on the conflict hint or **O** opens both sets
of changes at all three sizes. For compatible edits the keyboard path
from the board is **O m y s** to compare, preview the combination, apply
to memory and save. Scrolling for review is additional. The earlier
18/12/12 measurements include looking up the next date and preserve a
separate copy, so they measure a different outcome.

[PTY replay](../tests/draft_review.py) checks both text and Kitty, a second
writer during confirmation and Undo after combining. [Exact review](../tests/exact_review.py)
also distinguishes zero, one and two spaces at a wrap, invisible Unicode
and a new file that took a draft's intended name. A separate directory
entry or untrusted parent can still change outside the editor's control.
