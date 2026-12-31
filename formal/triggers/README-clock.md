# UTC minute ticker

## Acceptance cases

Begin pinning the journal one second before the Unix epoch. The pin and
final selection check take until second 0. For the test schedule
`59,0,2,3 * * * *`, the ready message must list UTC minutes 2, 3 and 59.
Polling immediately at minute 0 cannot offer or admit a run. A ticker
created before the wait used to offer minute 0 despite that ready message.

Move backward during the wait instead. If the listener samples minute −1
after the final check, the first advertised opportunity is minute 0.
Delaying the ready message across a second change of minute must keep
the same three dates. If polling first sees minute 2, skip minute 0.
An independent preview read can incorrectly promise an expired slot or
omit one the ticker will offer.

Start one second before Unix epoch in a matching UTC minute. Nothing
launches. Sample that second again, move backward, then cross the epoch.
Offer minute 0 once. A repeated sample at second 59 must not offer it again,
even if the original offer was busy or conflicted with an existing receipt.

Jump from startup to minute 1, which does not match. A backward correction
to minute 0 must not offer that missed minute. Jump instead to minute 2.
Only minute 2 is eligible. If the writer is blocked until minute 3 or the
clock moves backward to minute 1, reject the stale offer without charging
it. Sample minute 3 normally to make a fresh offer. After two durable
admissions, the dispatcher stops accepting work.

## Scope and evidence

Run `nix develop -c ./formal/triggers/check-clock`. Add `--traces` for the
predicted failures. [Clock.tla](Clock.tla) models one listener, eleven
signed Unix second observations in minutes −2 through 3, matching minutes
−1, 0, 2 and 3, and a two-run limit. Minutes 59, 60 and 62 complete the
three-date preview at the edge of this range. Any observation may follow
any other.

Startup follows a successful pin and final selection check. The initial
watermark stays unset through both operations. The next UTC sample
establishes the start minute and watermark together. The ready event
lists the next three matches from that sample even if time has moved
again. The event need not reach a remote reader before the next minute.
No durable admission can occur at or before the start minute. Through
the third advertised match, every admission must appear in that list.
A later jump can skip the entire preview.

Only a strictly larger ticker sample advances the maximum observed minute.
It consumes the opportunity before admission, including busy, duplicate
or conflicting receipts and stale offers. No backlog survives a refusal.

The writer reads current UTC time independently at its final check.
That read can reject the pending minute but does not poll for another
offer. A subsequent clock change can race the physical commit. The model
assumes either a durable admission or a refusal. [Guard and Ledger](README.md)
cover source authorization, cancellation and shared receipts. The local
maximum is lost on restart. Another ticker can still offer a minute that
has no durable receipt.

Weak fairness of successful setup and the admission decision means that
startup eventually reaches ready and a pending offer eventually receives
an answer. If polling also eventually observes a larger minute
whenever one remains available, the ticker reaches its limit or finishes
the last modeled minute. No successful launch is guaranteed.

TLC 2.19 found 896 states. An [independent oracle](clock_oracle.py)
scans minute-of-hour fields for the preview and enumerates possible
receipt subsets and UTC boundary observations directly. All 9,596
labelled transitions agree, including repeated samples. The runner checks
the exact observation sequence, watermark, preview and receipt for each
of five startup counterexamples. Only those five use one-second boundary
traces. The positive model allows arbitrary jumps and reversals.
The Rust test `first_offer_and_ready_dates_share_the_post_wait_minute` in
[listen.rs](../../src/listen.rs) checks both directions across the epoch.
[clock.rs](../../src/trigger/clock.rs) exercises delayed polls and missed
matches. The model assumes successful pinning and final checks. Real clocks,
arbitrary calendars, terminal output and storage still need separate tests.

| Controls | Expected failure |
|---|---|
| `prePinForward`, `splitForward` | Commit minute 0 despite announcing 2, 3 and 59. |
| `preCheckForward` | Freeze both values before final checks and commit the startup minute. |
| `prePinBackward`, `splitBackward` | Announce minute 0 despite a watermark already at 0. |
| `startup`, `backfill` | Offer the startup minute or an earlier skipped minute. |
| `rewind`, `unmatched` | Lower the maximum or fail to advance past a nonmatch. |
| `busy`, `conflict`, `stale` | Make a refused minute eligible again. |
| `old`, `early` | Commit after the wall clock has moved forward or backward. |
| `charge`, `limit` | Charge a refusal or admit a third run. |
| `Unfair` | Leave a writer waiting forever when fairness is removed. |
