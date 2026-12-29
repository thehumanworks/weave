# What must survive an edit and a run

Start on a small tap-only terminal. Place **diff** and **review**, wire the staged diff to the reviewer and save. A second writer adds **check** on the same diff and **synthesis** on both reviews, omitting coordinates. Open on a wide terminal, move a card, save again and run. Both orders must give synthesis the same two named inputs, exactly once. Run again. This time one reviewer prints a plausible answer and exits unsuccessfully. Synthesis must never launch, even if the successful review from the last run is still visible.

## Safety

| Property | A way it breaks | Enforcement point | Check |
|---|---|---|---|
| The document owns identity, configuration, wiring and world positions. | Resizing to a phone rewrites positions or saving drops an unfamiliar option. | Strict versioned reader and writer, reject unsupported fields. Fill only absent positions, independently of the viewport. | Generate edit and reload sequences. Compare the entire document and check the original subset after an external extension. |
| Moving, panning and rendering cannot change execution. | Port identity or join order is inferred from screen order. | Use stable names for bindings. Exclude geometry and view state from the executable plan. | Compare plans after arbitrary moves, renderer changes and narrow/wide resize. |
| A failed or stale save must leave the last good file intact. | A phone still holding the old graph overwrites the agent's extension. | Check the opened revision at save, serialise cooperating writers, replace atomically. Keep the draft on conflict. | Race stale saves and try malformed files and failed writes. External writers must cooperate for an atomic compare and replace. |
| No subprocess before whole-graph validation. Each required input has exactly one compatible source. | A bad port, cycle or invalid nested graph is discovered after a root has run. | Resolve every definition, binding, type and dependency before any launch. Allow fan-out. | An independent root writes a sentinel. It must never appear for invalid workflows. |
| A node starts at most once and only on complete, successful inputs from this run. | Two completions race, stdout arrives before a failed exit, or the last run fills a missing slot. | One authoritative run state per immutable plan invocation. Only a successful terminal outcome publishes a value. Bind by name, never by completion order. | Explore both orders, failures and reruns in a finite model. Compare implementation transitions and observe real process launches and input bytes. |
| Data stays data. | A review contains quotes, command substitutions, terminal escapes or a leading option. | Keep input separate from command source and options, sanitise display, bound capture and fail explicitly on lost results. | Pipe hostile text, multibyte chunks, large output and simultaneous stderr through real tools. |
| A gesture targets the visible object exactly once. | A tap ends as a drag or a resize leaves an old hit box active. | Share geometry between drawing and hit testing. Distinguish tap, drag and cancellation, keep keyboard routes to the same edits. | Replay isolated taps, drags and keys on narrow and desktop terminals, with and without graphics replies. |

## Progress and assumptions

For a finite acyclic graph, a pending node with a failed, cancelled or blocked prerequisite must become **blocked** with a cause, even while another prerequisite is unfinished. Propagate this through descendants. Independent ready nodes eventually run while capacity is available. Each invocation eventually terminates, including failure and cancellation. No success is required for progress.

Assume fair scheduling and delivery of process outcomes, a functioning OS that can start, time out or reap processes, and finite work or enforced deadlines. A child can fill both pipes, ignore input or leave descriptors open in descendants. Drain concurrently and bound the wait. Check a join with a failed and a slow branch, chained skips, timeouts and cancellation. Check temporal properties separately from safety. A bounded state search cannot establish OS behaviour or arbitrary graph sizes.
