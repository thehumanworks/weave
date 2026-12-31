# Did the webhook reach this listener?

Reviewed 2026-12-31. Someone watching the foreground terminal should be
able to distinguish a duplicate, a key conflict and a busy workflow as
the sender retries. A closed or slow terminal must never turn the retry
itself into a second run. [Activity](trigger-observation-research.md)
can explain which run holds the source. The journal has no record of
these other attempts.

## Baseline on macOS

I used the local Activity build based on `15dcbe9`, a disposable
[gated worker](../tests/trigger_receipts.py), fresh state per test and a
loopback sender. I watched stdout on real PTYs at 22×9, 38×20 and
124×35, then repeated with a pipe and `--json`. The sender made one
request at a time while the first worker waited.

| Sender action | HTTP | New listener output |
| --- | ---: | --- |
| Deliver a JSON object | 202 | Accepted and a run ID |
| Repeat the same key and bytes | 200 | None |
| Reuse the key with changed bytes | 409 | None |
| Send another key during work | 429 | None |
| Send a JSON array | 400 | None |

Each session launched one worker. JSON produced only `ready`, `accepted`,
`finished` and `stopped`. No request data appeared in the listener stream.
At 22 columns the accepted ID wrapped after 11 digits. At 38 columns the
last digit of the ID in the completion command landed alone on the next row.

I also seeded a disposable journal with 99,999 synthetic receipts beside
the first real one. A new key at capacity produced HTTP 503. Redelivering
the original or changing its bytes still produced 200 or 409 respectively.
None printed a listener event. The journal still held just one run.

I filled a stdout pipe after acceptance. The sender got 70 duplicate
responses in 114 ms. After 5.6 seconds without a free byte the worker was
still running. It completed normally after draining the pipe. Preserve
that behavior under backpressure. Timing varies with machine load.

With the PTY full *before* acceptance, the worker was already running but
no HTTP response arrived within 270 ms. In a second trial Ctrl+C cancelled
the worker, yet the listener only returned 202 and exited after I drained
the PTY. The original [listener](../src/listen.rs) wrote its acceptance
line before attempting the HTTP reply. [Output](../src/output.rs) made
pipes and sockets nonblocking. The PTY stayed blocking.

## Design decisions to test

* [Stripe CLI's listener](https://github.com/stripe/stripe-cli/blob/master/pkg/cmd/listen.go#L361-L381)
  pairs each response code with its event. Lead with the code and a short
  explanation. [HTTP 409](https://www.rfc-editor.org/rfc/rfc9110.html#section-15.5.10)
  needs the sender to check its key and payload.
  [HTTP 429](https://www.rfc-editor.org/rfc/rfc6585.html#section-4)
  can indicate when to try again. Preserve the sender’s `Retry-After`
  and direct the operator to **A** for the blocking run.
* [OWASP logging guidance](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html#data-to-exclude)
  and [OpenTelemetry HTTP conventions](https://opentelemetry.io/docs/specs/semconv/http/http-metrics/)
  support a short, fixed set of counters. Count authenticated admission
  decisions only. Exclude request fields, URLs, headers, delivery IDs,
  hashes, duplicate run IDs and payloads. A parser rejection remains
  visible at the sender. Keep
  [the existing lifecycle contract](../tests/trigger_webhook.py) intact.
* [journald rate limiting](https://www.freedesktop.org/software/systemd/man/latest/journald.conf.html#RateLimitIntervalSec=)
  reports when it drops messages. Try one optional cumulative summary per
  second per listener, with fixed integer fields for duplicate, conflict,
  busy and receipt limit. Show only changed categories on the terminal.
  Include nonzero totals on a clean stop so a quiet short session stays
  explainable. Count the decision even when the sender lost the reply.
  Discard counts on exit. Never use them to decide admission or recovery.
* Preserve HTTP reply priority. A full output queue must be able to skip
  an advisory frame before its first byte. Finish any partially written
  line. [Nonblocking pipe writes](https://man7.org/linux/man-pages/man7/pipe.7.html)
  up to `PIPE_BUF` are atomic. Keep a JSON summary under 512 bytes
  including its newline. Test sockets and PTYs separately.

Repeat the five-request sequence with a draining reader. Within two
seconds of the final request, the newest summary should count one
duplicate, one conflict and one busy decision. The array must contribute
nothing. Repeat with the full pipe and 70 duplicates. Expect one launch,
no cancellation, intact lifecycle lines and 70 duplicates on normal stop
after draining.

A PTY mock kept these seven rows together at all three sizes. This
measures fit only. Large counts still need a compact display.

~~~text
Run 0123456789abcdef
200 duplicate ×1
409 key conflict ×1
429 busy ×1
503 receipts full ×1
succeeded
Stopped · signal
~~~

On this Mac, reopening the [terminal device](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/ttyname.3.html)
with [nonblocking output](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/open.2.html),
`O_NOCTTY` and `O_NOFOLLOW` left the original descriptor blocking.
I verified the character device, device number and inode matched stdout.
When full, the separate descriptor returned `EAGAIN` and after draining
it wrote normally. Never redirect to a different terminal. Linux,
SSH, device replacement and stalls on regular files remain untested.

## Results after integration

The [executable test](../tests/trigger_feedback.py) now checks each of the
three sizes, a 22×9 PTY with newline translation disabled and a journal
at its receipt limit. Four rapid repeats yield a cumulative **200 duplicate
×4**, one conflict and one busy decision. The full run ID fits on a single
row at all three sizes. Very large totals can wrap. Malformed bodies and
wrong credentials do not contribute. To keep lifecycle consumers compatible,
JSON adds a single `webhook` object to `stopped` when counts are nonzero.
Human readers see changed categories live, at most once a second.

With a full 65,536-byte pipe, a separate offline probe sent 70 duplicates
in 0.499 seconds on this Mac. Exactly one worker ran and the reader got
intact lifecycle frames after draining. With a full PTY the HTTP sender got
202 and 200 and the gated worker completed before the reader drained it.
The five-second queue timeout with stdout and stderr on the same full PTY
now exits with status 2 without a blocking diagnostic, in both output modes.

An inherited PTY can lose its master without a signal. A separate trial
closed stdout while a writer held the journal. Previously the request
committed and the worker was cancelled. The listener now rechecks the
reader after the wait. The test sees 503, no run and no worker. A later
disconnect can still race admission. The [finite model](../formal/triggers/README.md)
includes that boundary. The [output model](../formal/triggers/feedback/README.md)
checks ordering, counted decisions and a stalled final write.
