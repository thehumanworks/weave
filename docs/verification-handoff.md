# Verify a phone-to-desktop handoff

Use a source checkout with Nix. These probes create disposable workflows
and journals. The agent team uses local stand-ins for Git, Claude, Codex
and Pi. No provider keys, network accounts or installed listeners are needed.

```sh
nix develop -c cargo build --locked
nix develop -c python3 -B tests/mcp_handoff.py --weave target/debug/weave
```

The [independent client](../tests/mcp_handoff.py) launches the normal
binary on pipes. Starting with [phone.json](../examples/phone.json), it
proposes the extra reviewer and synthesis from [review.json](../examples/review.json).
A human moves a card in a PTY and saves. The approved stale request must
leave those exact bytes intact. The client reads the new base, proposes
again and gets fresh approval. The desktop editor checks the saved graph.

## Follow the work

| Step | First attempt | Scoped retry from Codex |
| --- | --- | --- |
| Git | Produce one staged diff | Keep it |
| Claude | Review that diff successfully | Keep that review |
| Codex | Receive the same diff and fail | Receive the retained diff and succeed |
| Pi | Blocked by Codex, zero launches | Launch once with separate `claude` and `codex` inputs |

Compare the CLI, MCP summaries and the actual journal. Expect five
completed attempts across the two operations. The probe checks exact
input values from process receipts. In a local run, use **f** on the
blocked step to find the cause and **s** to preview the retry. Use **b**
in inspection or `weave show ID --inputs STEP --json` for saved inputs.
Treat these values as private. [Recover with a client](mcp.md#recover-a-saved-run)
describes how to restrict the client to a single workflow.

## Reproduce a failure in isolation

Run a row with `nix develop -c python3 -B tests/NAME.py --weave target/debug/weave`.

| NAME | What must survive |
| --- | --- |
| [mcp_workspace](../tests/mcp_workspace.py) | Create, edit and run from an empty directory over plain `weave mcp`. Keep a competing first save intact and reject reused grants. |
| [draft_review](../tests/draft_review.py) | A second disk edit during confirmation, a refused combination and Undo across a changed base. |
| [exact_review](../tests/exact_review.py) | Prompt differences at a line break, invisible Unicode and a competing first save. |
| [approval_ui](../tests/approval_ui.py) | Local review and revocation with a narrow screen and a desktop canvas. |
| [trigger_receipts](../tests/trigger_receipts.py) | Concurrent senders, worker ownership loss, explicit reconciliation and redelivery after forget. |
| [trigger_activity_ui](../tests/trigger_activity_ui.py) | A blocker under unrelated history, a held tap and another operator's repair. |
| [trigger_feedback](../tests/trigger_feedback.py) | Duplicate and busy requests, a full terminal, lost reader, deadline and cancellation. |
| [trigger_clock](../tests/trigger_clock.py) | A real UTC minute boundary during a journal writer wait. Allow two minutes for this separate probe. |

On macOS, the text and simulated Kitty PTY checks use 22×9, 38×20 and
124×35. [Starters](starter-research.md), [draft review](draft-review-research.md)
and [Activity](trigger-observation-research.md) describe the measured
interaction paths. These are local terminals. SSH latency and physical
touch accuracy remain unmeasured.

An Apple silicon Nix build on 2026-12-31 gave these local text PTY
measurements for an 8 MiB archived value. Times are p95 milliseconds
over 20 trials per size. Opening a saved run includes loading history.
The other columns measure actions inside the open run.

| Grid | Open saved | Inspect | End | Up |
| --- | ---: | ---: | ---: | ---: |
| 22×9 | 21.859 | 0.076 | 7.067 | 0.063 |
| 38×20 | 19.102 | 0.086 | 6.237 | 0.076 |
| 124×35 | 23.275 | 0.129 | 2.417 | 0.090 |

Repeat with `nix develop -c python3 -B scripts/bench_inspect.py --binary result/bin/weave --mib 8 --grid 38x20 --samples 20`
after building the package. Other checks were running on this host.
Use these numbers as observations, with no pass threshold.

## Repeat the full checks

```sh
nix develop -c ./scripts/check
nix develop -c ./formal/check --traces
nix build
nix develop -c ./scripts/check-binary ./result/bin/weave
```

The full gate includes an extracted archive smoke test and offline
provider replays. The additional [official SDK probe](mcp-research.md#local-verification)
needs cached crates for offline operation. The [models](../formal/README.md)
bound the number of clients, edits, operations and interruptions.
Their counterexamples include intentionally false boundary claims.
Even a committed receipt cannot establish whether an interrupted shell
command changed the outside world. Check the effect before resolving it.
