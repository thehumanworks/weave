# Confirming one foreground trigger session

## Acceptance cases

* Start on a valid saved report. With a controlling foreground terminal in canonical mode, approve a schedule or webhook using the current six digits and newline. A schedule needs no bearer. A webhook reads its bearer from the separate input stream only after approval.
* Leave the terminal detached, put the process in the background, change line mode, expire the dialog, interrupt it or submit a blank, short, incorrect or extended reply. EOF and an exact reply from the pipe also fail. No rejected reply permits reading the bearer, binding the socket or opening the journal.
* Save an edit while the prompt waits. The correct answer must still fail the comparison before reading the bearer. Save while the bearer is in flight and the next comparison must fail before binding. Change one option, workspace identity, file name, state path or byte spelling at a time. An exact restore before observation is eligible. A refusal survives a later restore.
* Replace the pinned journal before readiness. The session must refuse. Stop a ready session, start another and replay the previous invocation’s distinct answer. Only the new prompt can lead to another activation.
* An edit after the last check may precede a socket bind. Require that counterexample even on the correct model. Only the reviewed snapshot can be selected.

## Boundary and bounds

This model starts at successful preflight in `src/listen.rs` for
`weave listen FILE ID --confirm`. The explicit digest `--approve` path
stays separate. The schedule goes straight to a journal pin after a
successful comparison. The webhook adds a read and bind, each with its own
preceding comparison. Either kind checks again after pinning. Read, bind
and pin may fail and force closure. Here “pin” includes opening the local
journal, so refusal after this point may leave it on disk. Ready ends the
modelled handshake. Subsequent event acceptance, the source and writer
guards, and retries are covered separately in the parent directory.

One invocation has one prompt, one answer, at most one of each local
operation, at most one signal and at most one change. We explore each
selected field, terminal condition and journal replacement in isolation.
The changed condition can return to its original value once, except that
a 120-second expiry and a signal are irreversible. A check samples those
conditions together. A change between samples can go unseen and a signal
can race a pending operation. The test for `NoLateEdit` intentionally
fails on the unchanged good model. No atomic compare-and-bind is assumed.

A successful invocation may end and be followed by one fresh invocation
of the same kind with a *distinct* six-digit challenge. The answer classes
stand for a canonical line on the controlling terminal. The pipe case
has the right bytes on stdin but no terminal reply. The EOF and
missing-newline classes both refuse. The model excludes code collisions,
a compromised terminal and credentials. The challenge is a local gesture
of consent. A party that controls the terminal can answer the question.

`Settles` assumes weak fairness of the handshake. Terminal input eventually
resolves or times out, the process gets CPU time and all local I/O returns
or fails. This proves eventual refusal or readiness in this finite model,
without bounding real OS delays. It says nothing about later deliveries
or exactly-once external effects.

## Reproduction

Run `nix develop -c ./formal/triggers/consent/check` from the repository
root. Use `--traces` to see each predicted TLC counterexample. `--update`
uses the same checks and writes no fixtures. TLC 2.19 generated 3,760 states,
including 1,062 distinct states. The checker compares all 3,432 non-idle
labelled edges with an independent Python enumeration of two
ordered startup programs. The oracle derives the grant and attempted
operations from the position in each program. It compares example byte
strings and field values directly. It does not run Rust. See
`tests/trigger_confirm.py` for the independent process and PTY checks.

The 29 mutants and the additional boundary case each have a predicted
failure. The checker requires TLC’s matching result code and property name.
For the four skipped checks it also requires the exact final phase.

| Broken behavior | Expected witness |
| --- | --- |
| Grant too early, reuse a session or accept any of seven invalid replies | `OwnSession` fails before the first operation |
| Ignore one of four terminal conditions or a signal | `SafeTerminal` fails |
| Omit a comparison before bearer, bind, pin or readiness | `Current` fails at that gate |
| Ignore one of seven selection fields or a replaced journal | `Current` fails for that change |
| Rearm after observing a stale file, or reject an unobserved exact restore | `Closed` or `Exact` fails |
| Use the changed selection during a pending operation | `Frozen` fails |
| Correct code, but demand a file cannot change during a bind | `NoLateEdit` fails after the final pre-bind check |
