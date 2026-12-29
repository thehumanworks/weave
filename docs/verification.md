# Verification and measurements

The release test starts with [two cards saved by touch](../examples/phone.json) and a separate agent's [four-card edit](../examples/review.json). The first two cards stay at **(3, 0)** and **(7, 8)**. The second file leaves positions off Codex and Pi. The editor and `weave layout` place those cards without changing the original connection. The runtime reads one staged diff and passes it to both reviewers. Pi gets exactly one object keyed by reviewer name.

## What the model establishes

The [design note](invariants.md) preceded the implementation in commit `6133c4b`. The [TLA+ model and traces](../formal/README.md) cover the four-node fork and join over two runs, with two worker slots. Each launched node may succeed or fail. TLC 2.19 generated 189 states, 110 distinct, at depth 18 in each positive check.

- **Safety.** Each node starts at most once per run, using only complete successful inputs from that run. Failure immediately blocks pending descendants.
- **Progress.** With weak fairness for starts, outcomes and reset, ready nodes start and both invocations terminate. The model assumes the OS eventually delivers an outcome for every launch.
- **Counterexamples.** Allowing reuse of an old success made Pi mix two runs. Losing a failure notification let Pi wait forever even under fairness. The check requires both broken versions to produce their respective counterexamples.

The [Rust conformance test](../src/engine/conformance.rs) compares all 36 projected actions in 22 control states with TLC, including six resets. Another search exercises the actual Rust transitions on all 64 forward-edge subsets of four vertices, with one to four workers, both outcomes and permanent cancellation. It checked 45,962 actions over 21,656 states. Every action decreased the remaining-work rank. These are bounded checks. They assume a single scheduler owner and cannot prove pipe behaviour, OS responsiveness or arbitrary graph sizes.

## What ran

```sh
nix develop -c ./scripts/check
```

The [check script](../scripts/check) runs formatting, Clippy with warnings denied, Rust tests, schema comparison and validation, a local shell example, both PTY suites and TLC. The macOS Apple Silicon run passed 69 Rust tests. An unprivileged, network-isolated ARM64 Linux 6.18.68 guest passed 68 Rust tests. The extra macOS test checks pipe inheritance. Both targets passed the PTY suites. The static ARM64 and x86-64 Linux release binaries also passed the schema comparison, all example validations, local run and both PTY suites in separate QEMU guests. The x86-64 guest used CPU emulation.

| Check | What the test observes |
|---|---|
| [Round trips](../tests/graph.rs) and [file writes](../tests/document.rs) | Generated moves, disconnects, reconnects, permutations and reloads preserve the document and equivalent plan. Stale writers, duplicate fields, invalid saves and near-limit files exercise persistence. |
| [Validation and scheduling](../tests/workflows.rs) | An independent sentinel stays absent on preflight errors. Reusing a plan creates a new invocation. Failure blocks a join and its descendants before the other reviewer finishes. |
| [Real processes](../tests/process.rs) | Simultaneous stdin, stdout and stderr, split UTF-8, overflow, early EOF, timeout, cancellation, inherited pipes and process-group cleanup. |
| [Editor and CLI](../tests/acceptance.py) | A 38×20 tap-only sketch, stale save and 124×35 reopen. A temporary Git repository separates staged and unstaged changes. Local child executables record stdin and overlap, force each completion order and then fail one reviewer. Both interfaces show the cause and launch no Pi process on failure. |
| [Reusable nodes](../tests/package.rs) | Package boundaries, shared inputs, retained positions and nested references. The PTY test also creates and runs another instance. |

### Installed tools

The separate [provider test](../tests/providers.py) ran Claude Code 2.1.358, Codex CLI 0.180.0-alpha.5.1 and Pi 1.12.0 on macOS. It uses temporary homes, dummy credentials and a sandbox restricted to a local HTTP server for inference. Wrappers capture arguments and streams. Claude gets an extra `--bare` in this fixture. The server sends fixed streaming responses.

The headless run covered overlapping reviews, an HTTP 400 from each tool in turn, and a Pi token-limit response that produced empty stdout with exit code zero. Weave rejected that empty result. In one editor session, the test held each reviewer in turn until the other succeeded. Pi received both named results in both orders. The third run failed Claude and displayed one blocked node. The server and process logs showed no Pi launch.

To repeat on macOS, use direct executable paths if your shell resolves any of the three commands to a version-manager shim.

```sh
cargo build --locked
nix develop -c python3 -B tests/providers.py --editor \
  --claude "$(command -v claude)" --codex "$(command -v codex)" --pi "$(command -v pi)"
```

### Terminal and touch

<img src="images/iphone-kitty.png" width="225" alt="SwiftTerm with the two connected cards in Kitty mode on the iPhone simulator">
<img src="images/iphone-text.png" width="225" alt="The same two connected cards after switching to text in the iPhone simulator">

The images above are iPhone 17 simulator captures on iOS 27. The README desktop and narrow previews replay captured terminal cells and decoded image bytes. The following checks each cover a different part of the path.

- In a test app, [SwiftTerm's UIKit terminal view](https://github.com/migueldeicaza/SwiftTerm/tree/7d7fc0aed2c2b0ded4f3c8fdc446fbc56c18605d) forwarded simulated touch down/up events to a 38×38 Mac PTY over loopback. Nine taps in the Metal renderer saved a byte-identical phone file. A Swift compiler compatibility edit selected the library's existing byte-scanner fallback in this test app.
- SwiftTerm's Core Graphics renderer acknowledged the same probe but displayed the pixel layer upside down. The two replies were indistinguishable. Tapping **KITTY** switched to text in place. Repeating the sketch then saved the same bytes. The keyboard shortcut is **t**. To start directly in text, use `weave edit --text FILE`.
- Ghostty's terminal core, libghostty-vt 1.1.0, decoded the cropped RGBA placement below the labels. A deliberate image memory limit produced a real rejection after the probe. Dragging saved the same position after fallback. Zoom, missing pixel dimensions, resize during drag and image cleanup were also exercised. This check stops before GPU compositing.
- OpenSSH 10.6p2 client and server ran inside the isolated Linux guest using an SSH transport over pipes. Both text and Kitty sessions saved identical phone files, rejected a stale save, reopened the extension at desktop width and placed only the missing cards. A remote editor run of the local shell workflow also succeeded.
- The automated [graphics test](../tests/graphics.py) parses the actual PTY bytes, decodes zlib and base64 independently and checks a known pixel, image reuse, a drag burst, switching with an unsaved edit and a late upload error.

## What was measured

On an Apple M3 Ultra, macOS 27.4, Rust 1.99.0 release build, the four-card graph sustained 59.8–60 moves/s at a 60 Hz target. Each active case used 180 moves in a fresh 100×30 terminal. CPU is a percentage of one core for Weave alone. Memory is sampled peak resident size for Weave. Traffic is output to the PTY.

| Renderer and workload | Median ms | p95 ms | CPU | MiB | kB/s |
|---|---:|---:|---:|---:|---:|
| Text idle | — | — | 0.045% | 5.53 | 0 |
| Text drag | 0.321 | 0.667 | 1.51% | 6.23 | 104 |
| Text drag and streaming | 0.330 | 0.547 | 2.26% | 6.61 | 105 |
| Kitty idle | — | — | 0.042% | 7.12 | 0 |
| Kitty drag | 3.447 | 4.974 | 19.75% | 10.48 | 794 |
| Kitty drag and streaming | 3.268 | 5.015 | 19.49% | 11.06 | 793 |
| Kitty drag and streaming, twice the pixel pitch | 5.055 | 5.679 | 27.97% | 12.11 | 1,824 |

The [benchmark](../scripts/bench.py) times one mouse write through receipt of the complete matching frame at the new coordinates, including the Kitty payload. It emulates the probe response. A shell step writes 256-byte records to both stdout and stderr, about 18 KiB/s per pipe during the standard trial. The benchmark checks progress and the saved release position. Network transit, terminal decoding, screen refresh, finger latency and child resource use are excluded. Sampling may miss brief memory peaks. Use text on constrained links.

```sh
cargo build --release --locked
python3 scripts/bench.py --samples 180 --diamond
python3 scripts/bench.py --samples 180 --diamond --scale 2
python3 scripts/bench.py --samples 180
```

Raw reports include the tested binary's SHA-256 digest. See [1000×600](benchmarks/diamond.json), [2000×1200](benchmarks/retina.json) and [single node](benchmarks/single.json).

### Changes driven by the checks

The first architecture review examined how file validation, immutable plans, run state and rendering fit together. The final review exercised those boundaries through both interfaces. In particular, all deserialisation paths now reject ordinal task tags, saves check draft validity, a geometry edit can reuse validation, and a late observed exit cannot publish after the deadline. A parallel spawn stress test on macOS caught descriptors inherited by sibling processes. Serialising pipe creation and spawn fixed that race while keeping execution parallel.

A [controlled comparison](benchmarks/comparison.json) used the median of three 80-move trials per variant while streaming. At double pitch, clipping uploads to the visible graph cut p95 from 9.10 to 6.50 ms. Streaming compression cut it again to 5.58 ms. CPU went from 50.3% through 33.1% to 27.5%. That last change increased traffic from 1.61 to 1.82 MB/s, still below the original 2.24 MB/s. The variants were `4bc8144`, `d9ae2e8` and `7efb3db`. A separate queued-motion test led to processing each gesture event but drawing only the newest preview in a burst.

## Limits

No physical handset, cellular network, live provider account, model quality or paid inference was tested. The simulator and OpenSSH checks were separate. A terminal that never forwards taps needs keyboard input. Extremely dense layouts can obscure a wire behind another card. The inspector and wiring menus identify endpoints by name. A filesystem writer ignoring the advisory lock can race an update. Commands inherit user permissions, and a process that leaves its group can escape cleanup. See [operational bounds and the task contract](workflows.md).
