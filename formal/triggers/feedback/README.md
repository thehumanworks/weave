# Webhook feedback under backpressure

## Acceptance cases

* Deliver two attempts around one accepted job. Count an authenticated
  duplicate, conflict, busy response or receipt limit even when no text
  can be printed. A rejected bearer and an unavailable source contribute
  nothing. Their replies and the accepted run stay independent of display.
* Never insert an optional notice ahead of queued output. If its first
  write makes no progress, drop it. Once even one byte leaves the process,
  preserve the rest before any later line.
* Machine output contains no notices. A normal stopped frame reports the
  cumulative counts. A fully blocked reader may cause a terminal error,
  never a false successful shutdown or a stream with spliced lines.
* Let a queued frame expire, including after a partial write. No later
  diagnostic may start on that same stream.

## Scope and bounds

[Feedback.tla](Feedback.tla) starts after the ready message. It reads
two packet outcomes, one before and one after a successful admission.
The six classes are duplicate, conflict, busy, receipt limit, missing
authorization and source unavailable. The first four count. Each
combination is explored for human and machine output, including
conservative combinations of decisions that might not coexist in one
journal. The admission and worker outcome are inputs to this model.
The [admission model](../README.md) covers decision-making separately.

The [listener](../../../src/listen.rs) attempts a reply independently
of [feedback](../../../src/listen/feedback.rs). A human notice may be
attempted on a later poll while at least one cumulative count differs
from its last displayed value. It can retry an unstarted write or
combine several changes. The model allows any attempt time. It checks
the content and order of the work represented by each frame, abstracting
each line or group of lines as two bytes. The largest possible stream
has ten bytes including both notices. Output already accepted by the
kernel remains in an immutable prefix. Every subsequent frame follows
the unsent suffix.

The summary represents what is known at a normal stopped frame. JSON
omits zero-only counters and text can omit totals already shown.
Once a queued frame expires, the error path cannot start another
writer on the stream or finish with a spliced line. A terminal error
can leave a truncated final line. The [admission guard](../README.md)
separately checks reader loss during a journal writer wait.
`Settles` assumes weak fairness of non-idle steps, including eventual
return of local I/O and worker completion. Since there are finitely
many decisions and bytes, a retained frame must eventually drain or
hit a terminal error. An unstarted optional write can stutter without
extending the lifetime of a pending frame. `Timeout` requires the
deadline path to be available whenever any output remains pending.

This model omits exact elapsed time, the one-second throttle, byte
limits and saturation of production counters. The [output
code](../../../src/output.rs) checks frame age on flush. The deadline
cannot bound a kernel call that never returns. The model checks reply
selection, without assuming network delivery, terminal receipt or
successful output after a terminal error. It makes no guarantees about
external task effects.

## Reproduction

Run `nix develop -c ./formal/triggers/feedback/check`. Add `--traces`
to inspect each counterexample. `--update` performs the same checks and
writes no fixtures. TLC 2.19 found 5,182 distinct states out of 9,062
generated. The [oracle](oracle.py) reconstructs totals and expected
replies from packet transcripts and advances a separate byte FIFO.
It matches 6,576 labelled transitions, including would-block attempts.

| Broken variants | Required failure |
| --- | --- |
| auth, unavailable, reset, omit | Count an ineligible request, reset cumulative totals or skip a count under load. |
| reply, launch, early | Backpressure changes a reply, a refusal launches work or totals appear in machine output before stop. |
| machine, occupied, stall, forget | Start a machine notice, bypass queued output, retain an unstarted line or mark it as shown. |
| partial, accepted, finished, stopped | Discard a partial notice or lose an obligatory frame. |
| unbounded | Remove the terminal deadline while data remains pending. |
| retry | Splice a new diagnostic into a partial line on terminal error. |
