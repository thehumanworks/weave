# Schedules and webhooks

Use a UTC schedule for a recurring run and a webhook for JSON from a program on the same machine. Both live in the workflow file. **Saving a trigger leaves it idle.** Only a foreground `weave listen` process with your approval can admit events. Nothing gets installed.

## Try a one-run report

From an extracted bundle with Python 3, run `python3 scripts/try-trigger.py`. With a Cargo release build use `python3 scripts/try-trigger.py --weave target/release/weave`. For other builds substitute [your executable](../README.md#build-from-source). Read the preview. Type `RUN` to send ticket 73 over loopback or press Enter to decline. The demo checks the saved result and the original sample, then deletes its temporary journal. It only accepts the unchanged bundled example.

To make your own copy in Flow or Canvas, open a new file with `weave edit report.json`, choose **Starters → Event report → Save**, then **Run**. This processes ticket 42 offline. Tap **View** to inspect the JSON.

To work directly from the bundled example, use an empty scratch directory under the bundle root. The first line puts the bundled binary on PATH for this shell. The [example](../examples/triggers.json) connects a JSON input to a JSON output. It needs no provider account or shell task.

~~~sh
export PATH="$PWD/bin:$PATH"
mkdir report-demo
cp examples/triggers.json report-demo/report.json
cd report-demo
weave edit report.json --mobile
weave triggers report.json
weave run report.json --ephemeral
~~~

Press **T** or tap **Menu → Triggers** in Flow or Canvas. Choose **weekday → Review** for the next three 07:15 UTC weekday runs. Choose **inbox → Review** for the POST route. The first nine entries use **1** through **9**. The remaining seven use **a** through **g**. On a 22-column phone, tap **Next** to see more choices.

- **Schedule** offers Hourly, Weekdays at 09:00 UTC and Custom UTC. Use **Edit schedule** to change the time.
- **Webhook** asks for a unique ID. Its route is `/hooks/ID`. Keep authentication details outside the file.
- **Event input** picks a top-level JSON input by card number and name. A delivery replaces that sample for one run. **None** keeps all samples. Treat incoming data as untrusted, especially when a prompt or command consumes it.
- **Rename** changes the trigger ID and starts a new delivery namespace. Renaming the input card also updates its bindings. Clear them before deleting the card. **Remove** asks for confirmation and keeps the graph.
- In **Review**, press **c** or tap **Copy** for the preview command. It contains no approval. **Back** returns to the trigger settings. Use **Back** again to see the list, then **Back** for the editor. Press **z** to undo, **y** to redo or **s** to save. Cancelling the time, name or input picker returns to the same trigger.

Editor **Run** uses the current draft sample, including unsaved changes. CLI `run` reads the file. The unchanged report prints ticket 42. Press **Enter** to inspect a result, then **b** on a consumer for its saved named inputs. **Draft** and **Saved** describe the editor. They cannot tell whether another terminal has a listener.

For an agent-assisted edit, see the [MCP proposal example](mcp.md#propose-an-edit-to-one-file). Review the old and new definitions before granting one save. After the client saves, [compare the file with your draft](editor.md#compare-a-draft-with-disk) and preview the saved trigger again before arming it.

## Arm a schedule

From the working directory where all tasks should run, preview the saved file and one named trigger.

~~~sh
weave listen report.json weekday --max-runs 1
~~~

Check the absolute workflow, workspace, journal, next dates, input, limits and effects. Read the actual file, including commands, prompts, destinations and rollback hooks. Only use workflows you trust. **Shells and agents use your permissions.** The file-selection checks do not sandbox tasks or protect against data sent to a provider.

On a phone or desktop, add `--confirm` to review and start from the same terminal.

~~~sh
weave listen report.json weekday --max-runs 1 --confirm
~~~

Read the selection above the prompt. Scroll up for full names and hashes on small screens. Type the six digits shown and press **Enter**. A blank line cancels. The question goes to the foreground terminal even with `--json`. Over SSH, use an interactive shell with a PTY. The digits help prevent accidental starts. Anyone controlling the terminal can answer.

The review and startup checks share a two-minute window. Weave rechecks the file after you answer and after any wait for the journal. Declining the question leaves piped input unread. Stopping later can leave a newly opened journal or a consumed bearer. Wait for **Armed** or the JSON `ready` event before sending anything.

Without a terminal, repeat the preview command and append `--approve DIGEST` using the printed value. Choose one approval method per invocation.

Keep the listener running in the foreground. **Ctrl+C** stops intake and asks the runner to cancel active work. HUP and TERM also stop the session. If the workflow changes, the listener stops taking events and lets a committed run finish on its saved snapshot. Preview the new file before restarting.

- The digest identifies the workspace path and identity, state path, exact file bytes and source name, trigger and limits. It is public confirmation of the selection. Anyone with shell access as you can generate it. Each invocation needs explicit approval. Editing even whitespace changes the value.
- Choose a regular, singly linked file under the current directory with its exact name and capitalization. No symlinks, parent traversal or paths inside private state. Use a stable private `WEAVE_STATE_DIR`. Replacing the directory or database while armed stops admissions when detected.
- Defaults are `--jobs 4`, `--timeout 300` seconds per run and `--max-runs 100` newly admitted runs. Ranges are 1–8, 1–3600 and 1–1000. Timeout asks for cancellation. Finishing and journaling can take longer. Reaching the limit closes intake and waits for the last worker. A normal listener exit reports the session outcome. Inspect each run separately for task failure or timeout.
- `--json` prints one preview object. An armed process writes one JSON object per line, including `ready`, `accepted`, `finished` and `stopped`. A finished event has `status` and `timed_out`. `missed` reports a skipped slot or the beginning of a gap. `unavailable` signals a failed admission. Keep reading the stream. Disconnecting the output pipe stops the listener.

## UTC calendar

Use five numeric fields in order. **Minute** is 0–59, **hour** 0–23, **day of month** 1–31, **month** 1–12 and **weekday** 0–7 with Sunday 0 or 7. The schedule stays in UTC through daylight-saving changes.

| UTC expression | When |
| --- | --- |
| `15 7 * * 1-5` | Weekdays at 07:15 |
| `0 */4 * * *` | Midnight and every four hours |
| `0 9,17 1 * *` | First of each month at 09:00 and 17:00 |

Use numbers, lists, ascending ranges or `*`. Steps apply to a range or wildcard. Leave day of month or weekday as `*`. Weave rejects impossible dates and expressions over 256 bytes. Up to 16 triggers can share a graph.

The first eligible minute starts after the journal is ready. A slot that passes while you review the file or wait for the journal is skipped. Check **Armed** for the next time. There is no backfill. A forward jump skips old occurrences. A backward jump waits until the clock passes the last observed minute. A busy source or a late admission drops that slot. A second listener cannot claim the same scheduled minute again in the same scope.

On Friday 1 January 2027 at 07:15 UTC, the example schedule would deliver this object to the selected input.

~~~json
{"kind":"schedule","trigger":"weekday","scheduled_at":"2027-01-01 07:15 UTC","unix_minute":29979795}
~~~

## Receive a local POST

Preview `weave listen report.json inbox --max-runs 1`. Choose a fixed `--port` during preview or use the default `0` for an assigned port. An approved webhook reads one **private bearer** from piped stdin within ten seconds. Supply 32–128 random URL-safe ASCII letters, digits, hyphens or underscores with an optional final newline. Keep it out of arguments, logs and workflow files. Have your local launcher generate it in memory and pipe it directly, as in [the Python demo](../scripts/try-trigger.py).

With `--confirm`, pipe the bearer into the command in the same shell, including on the remote host over SSH. Answer the public challenge on the terminal. Never type the bearer there. The terminal and the pipe serve separate purposes.

Use the exact `http://127.0.0.1:PORT/hooks/inbox` URL from `ready`. This endpoint is for local programs. It has no TLS or remote provider signature handling. Keep it on loopback. Do not forward a public webhook to it.

| HTTP/1.1 request | Required value |
| --- | --- |
| Method and target | `POST /hooks/inbox`, no query string |
| `Host` | `127.0.0.1:PORT` |
| `Authorization` | `Bearer TOKEN` |
| `Idempotency-Key` | Stable delivery ID, 1–128 ASCII letters, digits or `._:-` |
| `Content-Type` | `application/json`, optional `charset=utf-8` |
| `Content-Length` | Body length in bytes, up to 65,536 |
| Body | One UTF-8 JSON object, unique keys at every depth |

Send one length-delimited request per connection. No chunking, compression or `Expect`. At most eight clients are read at once, with three seconds per request, 48 fields and an 8 KiB header limit. Senders should retry a lost reply with **the same key and identical body bytes**.

A bound event wraps the supplied object. The journal keeps the effective workflow, including the delivery ID and body. The listener never inserts a bearer into the event.

~~~json
{"kind":"webhook","trigger":"inbox","delivery_id":"demo-73","body":{"ticket":73,"title":"Review a report"}}
~~~

| Response | What to do |
| --- | --- |
| `202` with `run_id` | The pending run and receipt committed. Inspect that ID to learn the outcome. |
| `200` with `run_id` | That delivery already committed. Inspect the original ID, even if it failed. |
| `409` | The key was used with different bytes. Check the sender before issuing another event. |
| `429` | Another triggered run occupies the source. [Find the blocking run](#find-a-blocking-run) and honor `Retry-After`. |
| `503` | Check the listener, preflight, journal and receipt limit. Keep the same key on retry. |
| Other `4xx` | Correct the route, credential, framing, size or JSON. No new run was admitted. |

### Watch the listener terminal

After admission, **Run** shows the full 16-character ID even at 22 columns.
Use `weave show ID` for the result. A webhook listener also reports
cumulative counts for authenticated requests that reached admission.
Look for **200 duplicate**, **409 key conflict**, **429 busy** and
**503 receipts full**. Counts start over with each listener. They contain
no request data and cannot prove the sender received the reply.

Live notices are best effort and grouped at most once per second.
On normal shutdown any changes still pending appear with the stop reason.
With `--json`, only the final `stopped` event gains a `webhook` object
when at least one such decision occurred. Its fields are `duplicate`,
`conflict`, `busy` and `receipt_limit`. Malformed requests, rejected
credentials and other availability errors do not increment these counters.
Use the sender’s response for those. Counts are never saved in the journal.

Keep the output stream open. If the listener detects a disconnected reader, it stops intake and requests cancellation. A disconnect can race a launch. When a pipe or nonblocking terminal stays full, a queued line can time out after five seconds. A failed stream may end without a final message. Use **Activity** to check which runs were admitted. Ordinary files and terminals that cannot be reopened nonblocking only get the final counts and can stall on writes.

## Find a blocking run

Press **A** on the board or tap **Menu → Triggers → Activity**. For example, an interrupted **weekday** run can block a delivery to **inbox**. Look for **Blocked** at the top, even if newer runs succeeded. Tap the row or press **Enter** to see the run actions. Weave rechecks the run ID, revision and status first. If another operator changed the run, press **A** or tap **Refresh** and select it again.

From another terminal, use the same working directory and journal as the listener.

~~~sh
weave triggers report.json --activity
weave triggers report.json --activity --json
~~~

Activity checks the workflow path and the working directory’s path and filesystem identity. It shows up to ten recent trigger runs, newest first, including explicit replays. The blocker appears even if it predates all ten. JSON reports it separately as `activity.blocker` (or `null`), so the same ID may appear in `activity.recent`. Use **u** for older history and manual samples.

**Listener unknown** means the journal cannot tell whether a listener is armed. An empty list means no matching trigger runs remain in this journal. Opening Activity never creates a missing journal. Skipped schedule slots and refused requests leave no run. Check the foreground terminal for readiness and skips, and the sender for the HTTP response.

## Inspect and repair

Press **u** in the editor, choose a run, then **Inspect results**. The event card shows **Saved event**. Press **c** for that exact result or **C → Manual sample** for the draft value. On a receiving card use **b** to inspect the named input. **Source & run ID** shows the trigger and schedule time, if applicable. CLI `weave show ID --inputs received --json` reads the same evidence. Local history is private plaintext. Keep exports and terminal scrollback private too.

**Retry** retains successful inputs, including a saved delivery. **Fresh run** or `retry ID --all` repeats the saved snapshot with its original event and may repeat every effect. The new run records `replay_of`. Redelivery still returns the original ID. To use the draft sample instead, return to the editor and choose **Run**.

Only one triggered run per workspace and source may be active or interrupted, across trigger IDs, listeners, retries, replays and rollback. Check unknown effects before resolving an interruption. Independent manual sample runs can overlap. No receipt promises exactly-once external effects.

Receipts use the workspace, source name, trigger ID and kind, plus the scheduled minute or delivery ID. Different senders sharing one trigger must coordinate IDs. Changing the workflow in place keeps those receipts. Moving the source or using a different journal can start a new scope. `forget` removes the detailed run but retains a hashed receipt, body fingerprint and original run ID. A duplicate can then refer to a forgotten run. At 100,000 receipts per source, new deliveries stop. Keep the journal intact and reconcile external effects after any restore.

[Editor guide](editor.md) · [Recovery](recovery.md) · [Design comparisons](triggers-research.md)
