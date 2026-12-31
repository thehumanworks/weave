# Stopping a call on the stdio server

## Acceptance and refusal

Run an approved workflow with an isolated, slow local child. Observe its
progress, cancel the matching request and ask for another run before the
first worker stops. Weave must stay busy while draining that worker. A late
cancel for the first request must leave the next run alone. After cancellation
the server must not start another effect for the cancelled call, enqueue fresh
progress or publish its normal reply. Bytes sent before cancellation can
still reach the client.

Repeat with a deadline, input EOF and a termination signal. Deadline expiry
must be visible to a connected client. A closing server must stop admitting
calls, ask its worker to stop and wait for the worker to finish. Inspect the
journal and child markers independently. Silence alone cannot establish that
work stopped.

## Contract and bounds

Run `nix develop -c ./formal/mcp/lifecycle/check` from the repository root.
Use `--traces` for the counterexamples. The oracle needs no stored fixture.

[Lifecycle.tla](Lifecycle.tla) models the side-effecting calls in the
[stdio server](../../../src/mcp.rs). A pure analysis request can finish
and reply on EOF for one-shot scripts. That exception is outside this model.
The [approval model](../) checks exact consent and replay across processes.
Here dispatch is the last admission decision before the approved operation.
For execution, the [journal admission model](../README.md#journal-admission)
separates waiting for SQLite, the final stop check and the first commit.
An already admitted operation can still have effects after a stop.

* Two distinct calls share one slot. One extra request can probe a busy slot.
  One late cancellation for ID 1 can arrive while ID 2 is active.
* A worker starts ready. It can dispatch, or finish without dispatch if a
  check fails. Worker completion queues Done. The slot stays occupied until
  the server drains Done, including any earlier progress event.
* One worker update per call can be pending. A separate one-message output
  slot represents a write in transit. A stop prevents the server from
  forwarding a pending update. A message already committed to the transport
  may still arrive. A failed write starts shutdown, even if it belonged to a
  previous request.
* The deadline and explicit cancellation both signal the worker. A deadline
  queues one timeout result at drain. Explicit cancellation suppresses the
  result, including a timeout, if accepted before drain. EOF and a termination
  signal have the same closing transition. Both bar admission, signal an
  active worker and suppress new output for its call.

Weak fairness of `Work` assumes enabled work eventually advances, including
delivery of worker completion, and writes eventually finish or fail. Calls,
probes, observations and interrupts are finite. The server eventually has
no active call or pending output and, if closing, exits. This does not
establish timing, cancellation of arbitrary descendants, kernel pipe
behavior, recovery after process death or delivery of messages to clients.
Keep separate subprocess tests for those boundaries.

TLC 2.19 found 1,017 distinct states to depth 18 in [Safety.cfg](Safety.cfg).
[The Python oracle](oracle.py) represents a call by its expected result,
derives the stop signal from that result and the connection, and independently
enumerates 3,792 labelled non-idle transitions. The check compares every
source, event and destination.

## Deliberate faults

| Control | Counterexample |
|---|---|
| `overlap`, `reopen` | Admit the next call before the stopped worker drains, or accept work after close. |
| `cancel` | The server accepts cancellation but omits the worker signal. A ready worker starts. |
| `progress` | Forward an update after accepting cancellation. |
| `reply`, `timeout` | Send an ordinary result after cancellation or deadline expiry. |
| `override` | Let a later deadline override explicit cancellation. |
| `late` | ID 1's late cancellation stops ID 2. |
| `orphan` | Exit on EOF while the worker still owns the slot. |
| `hang` | Stop delivering worker completion after EOF. Shutdown can stall even under fair scheduling. |
| `arrival` | An intentionally stronger rule fails on the correct server. A progress write begins, cancellation is accepted, then that write arrives. |
