# Why did the other webhook return 429?

Reviewed 2026-12-31. The listener runs in one terminal. In another, someone on a phone needs to find the run that blocks **audit**, even if it came through **inbox** and newer sample runs succeeded. Opening the relevant recovery choices should take at most four taps. Losing the listener during work must still surface the interruption. An unavailable journal must never look like permission to run.

## Baseline on a second terminal

I used a disposable copy of [the report](../examples/triggers.json), a fresh state directory and the pre-change binary from the local tree based on `15dcbe9`. Each listener had a separate controlling PTY via [the confirmation fixture](../tests/trigger_confirm.py). HTTP stayed on loopback. I compared reopened views from the board, with text and simulated Kitty replies.

| Question | What the observer could establish |
| --- | --- |
| Is it armed? | Before the first delivery, both listeners running and both stopped gave identical `T 1 r`, `T 2 r` and `u` views. CLI `triggers`, `listen` preview and `runs` also matched. Only the listener reported readiness. |
| When is the next run? | The next calendar match fit at 22×9 in three keys via `T 1 r`. No run is promised at that time. |
| Was delivery refused? | The sender saw 400 for an array, 409 for a conflicting body and 429 for a busy source. No new history row appeared. The listener JSON stream gave no refusal event. |
| Did work fail? | After a 202, a local receiving step set to `exit 5` showed **failed · inbox** with `u`. From the event card, `u`, Enter, `i`, Tab exposed the step and exit status at every size. |
| Did an edit stop intake? | Appending a newline stopped both idle listeners with `changed` and exit 2. A fresh CLI preview had a different approval. The open editor still gave the same previews and history. |

I held one worker at [the receipt fixture’s gate](../tests/trigger_receipts.py), killed its owner, then released the worker. The effect completed after owner loss. **audit** returned 429 during work and after the interruption. The preview still said **Saved · foreground**. At 22×9 the history list shortened **inbox** to **inb…**.

| Board to **Resolve unknown** visible | 22×9 Flow | 38×20 Flow | 124×35 Canvas |
| --- | ---: | ---: | ---: |
| Menu → Runs & recovery → interrupted row | 3 taps | 3 taps | 3 taps |
| Same route with 16 manual runs before and 16 after, paging with Next | 11 taps | 5 taps | 4 taps |

Both rendering modes agreed. The same crowded history took 18 keys by linear scan (`u`, 16 × `j`, Enter). Page navigation can be faster. No recovery action was applied.

## After adding Activity

The [PTY test](../tests/trigger_activity_ui.py) repeated the 33-run case in text and simulated Kitty at all three sizes. **A**, **Enter** exposed **Resolve unknown** in two keys. **Menu → Triggers → Activity → Blocked** took four taps at every size. This saved seven taps at 22×9 and one at 38×20. The desktop count stayed at four. With an uncluttered history the existing three-tap route remains shorter.

After another operator repaired **inbox** and **audit** became the new blocker, Enter and a held tap on the stale row both required a refresh. Neither opened the replacement. The [CLI test](../tests/trigger_activity.py) also found an older interrupted rollback after ten newer replays.

## What to surface

- [systemd list-timers](https://www.freedesktop.org/software/systemd/man/latest/systemctl.html) shows next and previous activations for timers the manager knows about. Weave can label the calendar forecast and direct operators to their foreground terminal for readiness.
- [Kubernetes CronJob status](https://kubernetes.io/docs/reference/kubernetes-api/batch/cron-job-v1/) separates active jobs, last scheduling and last successful completion. Prioritize the run occupying the source. A later successful sample says nothing about capacity for a new event.
- [GitHub delivery history](https://docs.github.com/en/webhooks/testing-and-troubleshooting-webhooks/viewing-webhook-deliveries) keeps the sender’s request and response. Point operators to the sender for refusals. Avoid storing rejected bodies or headers in Weave.

Use the [existing occupancy query](../src/recovery/delivery.rs) and refresh owner status when asked. Match the same workspace, source and journal across trigger IDs, retries, replays and rollback. Generic `runs FILE` created a database on first use and returned the same file’s history from a different working directory. Prefer a scoped read of existing state. Show the blocker and open its existing recovery menu. Admission still rechecks under the writer lock.

A session registry could answer which idle listeners appear alive. It would need to handle several owners, crashes, journal replacement and stale observations. It still could not prove a sender reached the listener. Defer it until we see how often operators lose the original terminal. These local PTYs establish visibility and action counts. They leave real SSH latency and the frequency of that loss open.
