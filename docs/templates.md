# Wired inputs and templates

The test case is a shell running `ls -la` wired to a new shell. The second card
should start with `{{shell.out}}`. Appending ` > test.txt` must save the exact
listing. The plain command `cat > test.txt` must do the same with one input.
A literal dollar sign, a newline, or even another token in a filename must
survive. An agent should be able to ask about that listing inline.

| Invariant | How it could break | Enforcement | Check |
|---|---|---|---|
| One wire has one stable local name. | Renaming a producer, replacing a wire or packaging a node redirects a name to the wrong data. | Use the receiver's declared port. The editor initially names a new port after the sender. A token never adds a dependency or searches the graph. | Rename, disconnect, rewire, reuse a preset and run a package. |
| An invalid template prevents every launch. | A typo appears in a join after expensive work has started. | Check syntax and declared names in the existing primitive compiler, including definitions. A declared open port is still a draft. | An independent sentinel must stay absent. |
| Shell data stays on stdin. | Inserting stdout into shell source executes code. Arguments truncate binary data or exceed OS limits. | A leading sequence of references selects and concatenates byte streams in order. A fixed `/bin/cat` reads stdin. Only the author's redirect or pipeline follows it. Reject references elsewhere. | Redirect, append, pipe, repeated names, UTF-8, NUL, trailing newlines, shell metacharacters and size boundaries. |
| Prompt expansion is literal and bounded. | An upstream result contains a second token, quotes or sensitive instructions. Repetition exceeds memory limits. | Bind once, cap combined stdin at 8 MiB. Append only unmentioned inputs as the existing typed JSON. Treat all model input as untrusted. | Compare actual CLI stdin, including a result that looks like a token. |
| Loading a document or retrying a saved run preserves its meaning. | Old commands and prompts include literal double braces. A new wire silently replaces user work. | Explicit per-primitive `"template": true` in JSON. The editor opts in on insertion or editing a reference. Keep existing custom text. Single default shell becomes a reference. On adding a second port, restore the default JSON join for the bare starter. | Round trip, old literal, undo, recovery and tap-only editor checks. |

The scheduler and recovery state machine stay unchanged. All declared inputs
remain required, including those a shell template omits. Binding uses only
committed outputs from this run. A size error fails the consumer and blocks
its pending descendants through the existing transition. The scheduler's
bounded progress argument still requires eventual process outcomes.
