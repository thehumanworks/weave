# Weave 0.4 verification

The [routing guide](routing.md) starts with a [local loop](../examples/loop.json). It should publish draft 3. Lower the round limit to 2 and publication must stay blocked. For the design, read the [execution invariants](control-flow.md), [workflow file contract](browser.md) and [storage comparison](recovery-design.md).

## Bounded checks

TLC 2.19 completed the positive checks and rejected all **63** deliberately broken configurations, including those from [earlier versions](verification.md). The counts below are distinct states per configuration. The models share assumptions and cover different parts of the system. They do not establish correctness for arbitrary graphs or real device firmware.

| Model | Explored bounds | Distinct states | Safety check |
|---|---|---:|---|
| [Selection](../formal/branch/README.md) | 3 arms, scores and thresholds 0, ½ or 1, all or K of 1–3, optional fallback, both If outcomes | 5,834 | Inclusive qualification, capacity, declaration order for ties and empty selections |
| [Fork and Join](../formal/branch/Branch.tla) | 2 arms, 2 workers, independent prerequisite, 2 runs, 1 repair per run | 4,346 each for safety and liveness | Only selected inputs, immutable selections after success, no crossing run boundaries |
| [Iteration](../formal/iteration/README.md) | 1, 2 or 3 rounds, 2, 2 or 3 starts per node respectively, 2 reviewers, 1 owner loss and 1 repair | 1,383 / 2,299 / 5,474 | Correct round and attempt, no refund on a crash, no implicit request on recovery |
| [Round closure](../formal/iteration/Barrier.tla) | 2 rounds, 1 or 2 starts for a delayed producer | 14 / 19 | A later iteration cannot take the earlier one's credit |
| [Repeated undo](../formal/iteration_undo/README.md) | 4 slots including 2 occurrences of one task, 8 hook sets, 9 outcomes, interruption and confirmation | 1,704 / 5,088 | Reverse order, each eligible occurrence once after confirmation, unresolved effects require inspection |
| [Files](../formal/browser/README.md) | 1 editor, 1 competing writer, 2 paths with 3 possible saved contents, invalid or missing files, separate namespace crash check | 7,210 / 64 | Consent, revision comparison, exclusive destinations, recoverable moves under the filesystem assumptions |

**Progress** requires fair dispatch, working storage and workers that return, time out or can be stopped. A known impossible input eventually leaves a diagnostic or a reason to skip. The three-round model permits a wait for an operator after owner loss. The assisted variants assume reconciliation and resume. Finishing rollback also needs failures to cease. Operators can always request another fresh run. No property assumes an external command can be undone or repeated safely.

**Why the extra round check matters.** When an inactive arm skips a consumer, its slow producer can still be running. A Join can finish through the other arm. In the [unsafe variant](../formal/iteration/Raced.cfg) immediate feedback then lets round two spend the producer's only start. The closing Decision now waits for the entire round. A [socket-controlled test](../tests/flow_cli.py) holds that producer alive, then releases it to succeed or fail. Another control showed that propagating an unrelated failure before knowing the selected arms can incorrectly block a valid Join.

**Correspondence.** Rust checks [162 selection rows](../formal/branch/selection.tsv), [15 branch endings](../formal/branch/endings.tsv), [18 round transitions](../formal/iteration/transitions.tsv) and [72 undo orders](../formal/iteration_undo/orders.tsv) with interrupted prefixes. [Generated schedules](../src/engine/control.rs) add 96 cases with 1–12 rounds, variable budgets, changes of completion order, retries and restored records. Other tests generate edits, graph layouts, examples and threshold round trips. The fixtures compare projections of the models to production transitions. They do not cover every Rust execution.

## What ran in the implementation

The Nix development environment ran formatting and Clippy, **225 Rust tests**, the schema and ten examples, real subprocesses, the offline replay suite, PTY tests and the TLC checks. The default executable has no switch to send a credential to an alternate Decisions endpoint.

| Scenario | Observed result |
|---|---|
| [Manage workflows](../tests/browser_ui.py) | On an iPhone 17 Simulator, a 38×38 SwiftTerm session negotiated Kitty graphics. Taps and keyboard entry created a named file outside the launch directory, saved a new input, ran it, switched through Recent, renamed, duplicated and confirmed deletion of the copy. The renamed original matched the saved bytes. Both runs were readable by ID. A 22×9 PTY also covered directory selection, dirty edits and recovery. |
| [Structured reviews](../tests/structured_providers.py) | Each installed CLI received a typed contract. Both values of `approved` reached the correct writer and only that writer. A malformed Pi reply blocked publication. These cases used local replies. Live results are listed below. |
| [Four-way Decision](../tests/flow_cli.py) | Tested no match, a fallback, one match, several thresholds, all qualifying, top one, top two and a boundary tie. Checked reasons, a refusal in HTTP 200, an HTTP error, malformed results and no blind resend. |
| [Parallel Join](../tests/flow_editor.py) | Held two real subprocesses on separate sockets. After releasing either first, the other was still running, the Join was pending and no file existed. Releasing both produced the same keyed object. Inactive arms contributed no keys. |
| [Feedback](../examples/loop.json) | The CLI and editor reached draft three, published once and skipped the unused fourth round. The loop tests checked the exact previous input, model-free If history, occurrence IDs, selective retry and per-occurrence compensation. |
| Limits | A reviewer that never approves stopped at round two. The inspector named the closing occurrence, port and bound. No third child started. Retries consume the same logical node's start budget. Running an edited document starts new counters. |
| [Interruption](../tests/flow_cli.py) | Interrupted requests and loop bodies left unknown attempts. An operator could supply checked evidence, or mark the effect failed before an explicit retry. Repairing a reviewer kept the earlier scores and choice. A committed request was never silently reissued. |
| [Canvas](../tests/navigation.py) | Text and Kitty at 38×20 and 124×35 covered dragging, connecting in either direction, wheel and keyboard panning, focus, Tab, Shift+Tab and one-based node numbers. A separate graphics test decoded the pixel payload and checked fallback after a late error. |
| [Agent edit](../tests/recordings/handoff/README.md) | The phone-sized editor saved the seed, generator, Pi schema, If and feedback wire. A separate coding agent added two consumers without positions. A desktop save placed both and kept every original record and wire. Both editor and CLI produced the JSON review and `Approved draft 3` with synthetic local tools. |

[Simulator run](images/loop-success-040.png) · [Recent](images/recent-040.png) · [Delete confirmation](images/confirm-040.png). These are simulator captures. Physical phone behavior, network delay and touch latency remain unmeasured.

### Provider and credential boundaries

The [OpenAI guide](https://developers.openai.com/api/docs/guides/decisions) and [reference](https://developers.openai.com/api/reference/resources/decisions) informed the predicate contract. There was no configured environment key for a live Decisions test. The separate `test-transport` build accepts a fixed synthetic credential, sends only to loopback, and checks the request and response wire format, selection, errors, cancellation and recovery against a local server. **Live Decisions compatibility and score quality remain unverified.**

[Signed-in smoke test](../tests/recordings/live-structured/README.md) with a synthetic proposal during development. Codex 0.180.0-alpha.5.1 returned a structured rejection that routed to revision. Claude Code 2.1.358 and Pi 1.12.0 exited 1 and their dependants stayed blocked. The failures do not establish the underlying account state. The installed tools passed the [local provider checks](../tests/recordings/structured/README.md) through both CLI and editor. Seven local and three signed-in asciinema recordings preserve only the inputs and outputs needed for replay. No live service is needed for the regular checks.

[Linux credential tests](../tests/credentials.py) ran as an unprivileged user on a private D-Bus and GNOME Keyring. They exercised addition, replacement, override, deletion, locked or missing collections and an unresponsive bus. CLI and editor tests cover invalid overrides, masked entry, the child environment and secret scans. The macOS build links Security.framework. The real login Keychain was left untouched. Weave cannot keep a secret private if someone types it into a workflow or runs code that reads it independently.

### Durability and upgrades

The [cold-boot check](../tests/cold_boot/README.md) used the Linux ARM64 release on ext4 in QEMU. **13 boots, 12 forced power cuts**, 12 unsynced controls lost as expected and 11 successful SQLite integrity and foreign key checks. The guest lost all writes since the last flush. Tests covered workflow publication, forward and undo intents, media, reconciliation in a loop, a committed choice and file management. This test exercises one filesystem and a storage device model. A filesystem that ignores flushes, a noncooperating writer or a network filesystem falls outside these guarantees. Commands can outlive the owner. Rollback can run declared hooks in reverse order. It cannot promise exactly-once external effects.

The [upgrade test](../tests/upgrade.py) used the prior 0.3 executable to create real databases. Read-only inspection kept the document, database, snapshots and events intact. Then 0.4 retried media after deleting its original source, continued a failed rollback and reconciled interrupted forward and undo work. **No migration is needed.** Version 1 JSON now has additional task kinds and optional fields. Use 0.4 for new runs. Keep older clients away from a shared state directory. The new environment filtering matters to shell commands that previously relied on `OPENAI_API_KEY`. See the [upgrade notes](recovery.md#upgrading-from-03).

Two independent review passes ran in separate worktrees. The first found six issues. The second verified the fixes for renamed-file protection, iteration ordering, static If compatibility, leaking response keys in errors, selecting the right output occurrence and displaying exhausted retries. It also found a pre-release upgrade case. Reproducing that case against the earlier binary led to a final regression test. An otherwise valid saved run with a newly invalid If input can still be inspected and compensated. The invalid input blocks forward execution.

## Measurements against 0.3

Apple M3 Ultra, macOS 27.4, native ARM64 release binaries. [Raw trials with binary hashes](benchmarks/0.4/) include the exact versions in [flow.json](benchmarks/0.4/flow.json). Values are sample medians on this machine. Timing differences small relative to run-to-run variation should be rechecked on the target hardware.

### Editor

Each entry compares **0.3 → 0.4**. There were three independent 180-sample trials of each case, a fresh process for each, alternating which build ran first. The [PTY benchmark](../scripts/bench.py) moves a card on a four-node graph at 60 Hz and checks the final saved position. The stream case also runs a child writing 256-byte records to both stdout and stderr. The terminal is 100×30 with a simulated Kitty negotiation at 10×20 or 20×40 pixels per cell.

| Mode | Load | Median p95 (ms) | CPU (% one core) | Peak RSS (MiB) | PTY (MiB/s) |
|---|---|---:|---:|---:|---:|
| Text 1× | idle | — | 0.05 → 0.05 | 6.17 → 6.64 | 0.00 → 0.00 |
| Text 1× | drag | 0.53 → 0.56 | 1.33 → 1.45 | 6.83 → 7.33 | 0.10 → 0.10 |
| Text 1× | stream | 0.51 → 0.53 | 2.06 → 2.18 | 8.86 → 9.45 | 0.10 → 0.10 |
| Kitty 1× | idle | — | 0.04 → 0.05 | 7.75 → 8.30 | 0.00 → 0.00 |
| Kitty 1× | drag | 4.08 → 4.56 | 15.34 → 17.84 | 11.28 → 11.61 | 0.76 → 0.76 |
| Kitty 1× | stream | 4.05 → 4.48 | 16.40 → 18.68 | 14.27 → 13.69 | 0.76 → 0.76 |
| Text 2× | idle | — | 0.06 → 0.06 | 6.19 → 6.64 | 0.00 → 0.00 |
| Text 2× | drag | 0.72 → 0.75 | 1.83 → 2.13 | 6.86 → 7.33 | 0.10 → 0.10 |
| Text 2× | stream | 0.71 → 0.70 | 2.96 → 3.07 | 8.89 → 9.41 | 0.10 → 0.10 |
| Kitty 2× | idle | — | 0.06 → 0.06 | 10.94 → 11.38 | 0.00 → 0.00 |
| Kitty 2× | drag | 5.62 → 5.56 | 28.18 → 27.72 | 11.58 → 12.48 | 1.74 → 1.74 |
| Kitty 2× | stream | 5.71 → 5.57 | 28.12 → 27.95 | 13.81 → 14.36 | 1.74 → 1.74 |

The lowest median drag rate was 59.9 moves/s. Standard-pitch Kitty showed a regression of 0.43 ms during streaming and 2.28 percentage points more CPU. The two sets of standard-pitch p95s overlap. At twice the pixel pitch the median was 0.14 ms lower. Idle memory increased by about half a MiB. Use text to reduce CPU and bandwidth on a constrained link.

Latency starts at the mouse write and ends when the complete matching frame arrives at the PTY. It excludes terminal decoding, display refresh, touch hardware and network transfer. CPU and sampled RSS are for Weave alone. Sampling can miss short peaks.

### Execution and journal

[The execution benchmark](../scripts/bench_flow.py) ran five measured trials per case, reversing the order on alternate trials. Each used four workers, fresh state and a checked JSON report. The tables include process startup. CPU and peak RSS use `wait4`. Concurrent resident memory is not summed. State is logical bytes after exit before opening the database. WAL is the peak length sampled about every 2 ms during one separate warm-up, a lower bound.

| Durable case | Wall (ms) | CPU (ms) | RSS (MiB) | State (KiB) | Events | Commits | WAL (KiB) |
|---|---:|---:|---:|---:|---:|---:|---:|
| 4 nodes, 0.3 | 94.1 | 15.0 | 7.83 | 28 | 12 | 9 | 181 |
| 4 nodes, 0.4 | 95.6 | 18.4 | 8.30 | 28 | 12 | 9 | 181 |
| 256 nodes, 0.3 | 2424.9 | 333.2 | 9.58 | 268 | 768 | 513 | 4036 |
| 256 nodes, 0.4 | 2476.7 | 341.4 | 10.22 | 268 | 768 | 513 | 4036 |
| 256, If selects all | 2431.6 | 338.6 | 10.27 | 268 | 768 | 513 | 4036 |
| 256, If selects half | 1292.8 | 193.6 | 10.22 | 248 | 641 | 259 | 4032 |
| 3 rounds, cap 3 | 170.0 | 27.4 | 8.61 | 36 | 33 | 23 | 418 |
| 3 rounds, cap 84 | 171.7 | 32.9 | 9.41 | 136 | 519 | 23 | 567 |

The matched 256-node run was 2.1% slower and used about 0.64 MiB more peak memory. Event count and closed database size were unchanged. With `--ephemeral`, the same graph took 15.21 → 14.75 ms. The If variants took 22.47 and 20.72 ms without history. With history, starting half the consumers saved 254 commits. Even skipped consumers still have an auditable outcome.

Expanding to 84 possible rounds instead of three added 100 KiB to the closed state and about 0.8 MiB of peak memory for the same three executed rounds. Both needed 23 commits. Keep bounds close to expected use. Weave limits the full expansion to 256 occurrences and 8 MiB of configuration. Independent bounded loops are supported. Nested or overlapping loops, early exits through the body and repeated native file writes inside a loop are rejected.

### Repeat the checks

Use the [recorded interactions](../tests/recordings/README.md) for offline checks. Run the following in the source tree with a 0.3 binary available for comparison.

```sh
nix develop -c ./scripts/check
nix build
nix develop -c python3 -B tests/upgrade.py --previous /path/to/0.3/weave --weave result/bin/weave
nix develop -c python3 -B scripts/bench_flow.py --baseline /path/to/0.3/weave --binary result/bin/weave --samples 5
nix develop -c python3 -B scripts/bench.py --binary result/bin/weave --diamond --samples 180 --scale 1
nix develop -c python3 -B scripts/bench.py --binary result/bin/weave --diamond --samples 180 --scale 2
```

Use the same benchmark commands with the shipped binary for a like-for-like comparison. Compiler and library versions in the Nix build can differ. The [power-cut harness](../tests/cold_boot/README.md) and [isolated Secret Service test](../tests/credentials.py) have separate host requirements.
