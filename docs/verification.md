# Verification and measurements through 0.3

See the [0.4 release checks](verification-0.4.md) for workflow files, conditional execution, bounded loops, interrupted decisions, upgrade tests and the current performance comparison. The results below preserve the earlier baselines.

The release test starts with [two cards saved by touch](../examples/phone.json) and a separate agent's [four-card edit](../examples/review.json). The first two cards stay at **(3, 0)** and **(7, 8)**. The second file leaves positions off Codex and Pi. The editor and `weave layout` place those cards without changing the original connection. The runtime reads one staged diff and passes it to both reviewers. Pi gets exactly one object keyed by reviewer name.

## What the models establish

The [initial invariants](invariants.md), [recovery design](recovery-design.md), [template rules](templates.md) and [native data design](data-nodes.md) describe failure cases and enforcement points. They preceded their corresponding implementation changes. TLC 2.19 checked seven **bounded** specifications. Counts below are distinct states per positive check, with repeated searches of the same model counted once.

| Specification | Bound | States | What was checked |
|---|---|---:|---|
| [Scheduling](../formal/README.md) | Four-node fork and join, two workers, two runs | 110 | At most one launch per step per run, exact current inputs, publication on success, blocking and eventual termination. |
| [Document saves](../formal/save/README.md) | Two writers, file and directory sync, crash | 380 | Stale drafts cannot overwrite a cooperating writer. A successful save survives a crash. After publication a directory error leaves the editor able to retry. |
| [Ownership](../formal/ownership/README.md) | One operation, two clients, three attempts | 5,367 | One owner, intent before launch, rejection of stale decisions, no automatic replay of an uncertain effect. |
| [Retry](../formal/retry/README.md) | Two runs of the fork and join, up to two retries per run | 1,134 | Successful results survive same-run repairs. Fresh runs start empty. A second failed parent can still block the join. |
| [Automatic rollback](../formal/retry/Automatic.tla) | One run, two retries, two policies, all 16 hook sets | 11,136 | Only a new worker failure in this invocation can trigger automatic compensation. |
| [Compensation](../formal/compensation/README.md) | Four nodes, serial undo worker, crash and reconciliation | 2,448 | Frozen forward work, reverse dependency order across gaps, confirmed hooks skipped, no blind replay. |
| [Media](../formal/media/README.md) | One writer and a competing publisher, fault and retry, safety only | 188 | Published files are complete, exclusive creation protects competing writes, successful private snapshots and acknowledged exports survive crashes, ambiguous attempts require reconciliation. |

**Progress assumptions.** A fair scheduler eventually starts ready work and observes each outcome. Processes must return or the OS must enforce cancellation and timeouts. A failed prerequisite closes its pending descendants in the same transition. An interrupted owner leaves a visible recovery decision. Completing recovery also needs cooperating clients, reliable storage, eventual cessation of faults and an operator who checks what happened before resolving uncertain effects.

**Counterexamples.** The suite requires 31 deliberately broken variants to fail for the expected reason. Reusing an earlier review gave Pi inputs from different runs. Dropping a failure notification stranded Pi. Treating *any* saved failure as a reason to roll back undid a successful scoped repair. Looking at *any* saved cancellation hid a new worker failure. These last two traces led to [regression tests](../tests/recovery.rs) and an invocation-specific trigger. The 12 media controls show the effect of weakening sync, publication order and recovery guards.

**Implementation correspondence.** The [scheduler search](../src/engine/conformance.rs) compares 36 projected TLC actions and 17 restart decisions with Rust. Across all 64 subsets of the forward edges on four ordered vertices, one to four workers, both outcomes and cancellation, it visited 22,952 states, checked 45,962 transitions and exercised 17,848 repairs. The [rollback comparison](../src/recovery/conformance.rs) checks six success sets crossed with 16 hook sets and every confirmed prefix. These checks cover the modelled decisions. File publication has a separate [mapping to Rust and fault tests](../formal/media/README.md#rust-boundaries). No code-level proof of the filesystem implementation is claimed. Real filesystems, child processes and larger graphs require separate tests.

## What ran

```sh
nix develop -c ./scripts/check
```

The [check script](../scripts/check) runs formatting, Clippy with warnings denied, Rust tests, schema comparison and validation, local execution, six Python suites and TLC. Weave 0.3 passed 156 Rust tests on Apple Silicon macOS and 154 each on Linux ARM64 and x86-64. The additional macOS checks cover inherited pipes and equivalent Unicode filenames. The Linux guests ran without a network as UID 1000, with hardware virtualisation on ARM64 and CPU emulation on x86-64. Both static releases exercised the PTY and CLI suites. All four 0.2 example documents retained their IDs, wiring, configuration and positions through 0.3. A new client reopened a failed 0.2 run, retried one branch, rolled back and forgot the run. Literal braces kept their original behaviour. The old reader rejected the new tasks.

| Check | What the test observes |
|---|---|
| [Round trips](../tests/graph.rs) and [file writes](../tests/document.rs) | Generated moves, disconnects, reconnects, permutations and reloads preserve the document and equivalent plan. Stale writers, duplicate fields, invalid saves and near-limit files exercise persistence. |
| [Validation and scheduling](../tests/workflows.rs) | An independent sentinel stays absent on preflight errors. Reusing a plan creates a new invocation. Failure blocks a join and its descendants before the other reviewer finishes. |
| [Real processes](../tests/process.rs) | Simultaneous stdin, stdout and stderr, split UTF-8, overflow, early EOF, timeout, cancellation, inherited pipes and process-group cleanup. |
| [Editor and CLI](../tests/acceptance.py) | A 38×20 tap-only sketch, stale save and 124×35 reopen. A temporary Git repository separates staged and unstaged changes. Local child executables record stdin and overlap, force each completion order and then fail one reviewer. Both interfaces show the cause and launch no Pi process on failure. |
| [Reusable nodes](../tests/package.rs) | Package boundaries, shared inputs, retained positions and nested references. The PTY test also creates and runs another instance. |
| [Wired values](../tests/templates.rs) and [native nodes](../tests/data_nodes.rs) | Shell redirects, no recursive expansion, typed JSON joins, raw media pipes, byte-exact file writes, broken stdout, retained media checks and retries. |
| [Path aliases](../tests/path_aliases.rs) and [file storage](../src/storage.rs) | Cross-directory aliases, writer ordering, exclusive creation, cancellation during sync, destination durability errors and corruption of retained media. |
| [Journal failures](../tests/recovery.py) and [editor recovery](../tests/recovery_ui.py) | Kill an owner while its children survive, refuse competing or stale decisions, abort commits before and after a real effect, interrupt undo. Hang up an editor with an unsaved command, keep the file intact and retry the cancelled consumer from the CLI. |
| [Recovery semantics](../tests/recovery.rs) | Restage the diff and change commands, repair a selected package with another branch still failed, compare a fresh run, fail an undo hook, continue and verify the actual order. |

### Seven simulated power cuts

The [cold-boot harness](../tests/cold_boot/README.md) ran the Linux ARM64 release on ext4 through eight QEMU boots. The host killed the VM and discarded every write since the last flush. An unsynced 4 KiB control write disappeared at each of the seven cuts. The saved layout digest survived all seven. The six reboots with a journal passed SQLite integrity and foreign key checks. A forward step and a compensation hook interrupted while running came back as **unknown**. Recovery refused replay until explicit reconciliation.

For the media case, a deferred SQLite constraint rejected the writer’s result transaction after file publication. We cut power with the original graph and input only in guest RAM. Both the 2,097,408-byte export and the private snapshot survived. Weave accepted matching evidence, refused to overwrite a competing file, then retried the remaining writer. The next reboot verified both files and attempt counts 1/1/2. Forgetting the run retained the exports and removed the private snapshot. This experiment assumes honest flushes. It excludes torn sectors, reordered writes and physical host power loss.

### Recorded interactions and installed tools

The [six sanitised asciinema recordings](../tests/recordings/README.md) from 0.2 capture process arguments, stdin, stdout, filtered errors and exits for a synthetic staged diff. We replayed them against 0.3. The test combines several capture passes. **Codex returned a live review.** Claude reported its weekly limit and Pi reported an expired sign-in. For the successful Claude and Pi responses the installed tools consumed scripted local HTTP replies. A separate local error forced the initial Claude failure. No live three-provider success is claimed.

```sh
python3 -B tests/recording.py --weave target/release/weave --speed 1
python3 -B tests/record_editor.py --weave target/release/weave
python3 -B tests/record_editor.py --weave target/release/weave --listing
```

Replay runs offline. It checks exact arguments and input bytes, restages the repository, and verifies attempts and history. With `--speed 1` it reproduces stdout and exit timing. Filtered stderr is emitted up front. The editor test verifies displayed failures, the retry plan and final output. The release video shows a paced replay of those recordings.

The separate [provider test](../tests/providers.py) ran Claude Code 2.1.358, Codex CLI 0.180.0-alpha.5.1 and Pi 1.12.0 on macOS. It used disposable homes, dummy credentials, a sandbox and a loopback HTTP server. Wrapper scripts captured arguments and streams. Claude got an extra `--bare` in this fixture.

The CLI test checked literal text, an inline JSON object with a 21-digit ID and a text file inside both review prompts. An apparent variable in the text stayed literal. The test compared stdin with the local HTTP requests and verified Pi’s reply on disk. It also exercised overlapping reviews, an HTTP 400 from each tool, selective repairs after restaging, and a Pi token-limit response with exit zero and empty stdout. Weave rejected the empty result. In one editor session each reviewer finished first once. Pi got both named results in both orders. On the failed rerun the editor showed the cause, and neither server nor process logs recorded a Pi launch.

To repeat on macOS, use direct executable paths if your shell resolves any of the three commands to a version-manager shim.

```sh
cargo build --locked
nix develop -c python3 -B tests/providers.py --editor \
  --claude "$(command -v claude)" --codex "$(command -v codex)" --pi "$(command -v pi)"
```

### Terminal and touch

<img src="images/iphone-kitty.png" width="225" alt="SwiftTerm with the two connected cards in Kitty mode on the iPhone simulator">
<img src="images/iphone-text.png" width="225" alt="The same two connected cards after switching to text in the iPhone simulator">

The images above show the original phone sketch. For 0.3 we ran the packaged Apple Silicon binary on a Mac PTY attached over loopback to [SwiftTerm’s UIKit terminal view](https://github.com/migueldeicaza/SwiftTerm/tree/7d7fc0aed2c2b0ded4f3c8fdc446fbc56c18605d) with Metal and Kitty on a simulated iPhone 17 running iOS 27. The test app selected SwiftTerm’s byte-scanner fallback for compiler compatibility. All interactions used SGR presses and releases.

- Nine taps saved the exact two-card phone example. Seven taps completed the [recovery flow](../README.md#retry-just-the-failed-work) with attempts 1/1/0 → 1/2/1.
- Nine taps saved [two shells with the generated variable](images/shell-wire.png). Two more opened [the help page](images/inputs-help.png). The desktop PTY test ran `ls -la`, redirected it using that variable and compared every byte.
- Twenty taps selected video on two file nodes, wired them, saved and copied a real 320×180 MPEG-4 clip. The original and [export](images/video-details.png) matched at 112,270 bytes. Changing the input to a 75,631-byte clip left the original export protected. Enabling replacement produced the exact second clip. The input’s default name `input.txt` demonstrates that port type is explicit.

The [automated graphics test](../tests/graphics.py) reads the real PTY bytes, decodes zlib and base64 independently and checks a known pixel, image reuse, a drag burst, switching with an unsaved edit and a late upload error. The following terminal-specific checks were made on 0.1.

Earlier interoperability checks used these additional environments.

- SwiftTerm's Core Graphics renderer acknowledged the same probe but displayed the pixel layer upside down. The two replies were indistinguishable. Tapping **KITTY** switched to text in place. Repeating the sketch then saved the same bytes. The keyboard shortcut is **t**. To start directly in text, use `weave edit --text FILE`.
- Ghostty's terminal core, libghostty-vt 1.1.0, decoded the cropped RGBA placement below the labels. A deliberate image memory limit produced a real rejection after the probe. Dragging saved the same position after fallback. Zoom, missing pixel dimensions, resize during drag and image cleanup were also exercised. This check stops before GPU compositing.
- OpenSSH 10.6p2 client and server ran inside the isolated Linux guest using an SSH transport over pipes. Both text and Kitty sessions saved identical phone files, rejected a stale save, reopened the extension at desktop width and placed only the missing cards. A remote editor run of the local shell workflow also succeeded.
## What was measured

### Dragging while output streams

On an Apple M3 Ultra, macOS 27.4, Rust 1.99.0 release build, the four-card graph sustained 59.9–60 moves/s at a 60 Hz target at standard pitch. Each active case used 180 moves in a fresh 100×30 terminal. CPU is a percentage of one core for Weave alone. Memory is sampled peak resident size for Weave. Traffic is output to the PTY.

| Renderer and workload | Median ms | p95 ms | CPU | MiB | kB/s |
|---|---:|---:|---:|---:|---:|
| Text idle | — | — | 0.046% | 6.08 | 0 |
| Text drag | 0.266 | 0.497 | 1.315% | 6.75 | 104 |
| Text drag and streaming | 0.205 | 0.366 | 1.860% | 8.92 | 105 |
| Kitty idle | — | — | 0.044% | 7.69 | 0 |
| Kitty drag | 3.298 | 4.945 | 18.921% | 11.19 | 793 |
| Kitty drag and streaming | 3.467 | 5.044 | 20.078% | 12.95 | 793 |
| Kitty drag and streaming, twice the pixel pitch | 5.069 | 5.700 | 27.585% | 14.39 | 1,823 |

The table shows the first trial. Two more runs with the same executable checked how much the standard-pitch result varied while streaming. The numbers below are the median of three per-trial p95 values, with the full range in parentheses. Text measured **0.423 ms** (0.366–0.522 ms). Kitty measured **4.968 ms** (4.740–5.044 ms). See [trial two](benchmarks/0.3/diamond-2.json) and [trial three](benchmarks/0.3/diamond-3.json).

The [benchmark](../scripts/bench.py) times one mouse write through receipt of the complete matching frame at the new coordinates, including the Kitty payload. It emulates the probe response. A shell step writes 256-byte records to both stdout and stderr, about 20 KiB/s per pipe during the standard trial. The benchmark checks progress and the saved release position. Network transit, terminal decoding, screen refresh, finger latency and child resource use are excluded. Sampling may miss brief memory peaks. Use text on constrained links.

```sh
cargo build --release --locked
python3 scripts/bench.py --samples 180 --diamond
python3 scripts/bench.py --samples 180 --diamond --scale 2
python3 scripts/bench.py --samples 180
python3 scripts/bench_recovery.py --samples 30
```

Raw reports include the release executable’s SHA-256 digest. See [1000×600](benchmarks/0.3/diamond.json), [2000×1200](benchmarks/0.3/retina.json) and [single node](benchmarks/0.3/single.json).

### Cost of durable runs

The [recovery benchmark](../scripts/bench_recovery.py) ran four shell steps with a 64 KiB input on the same Mac. Each of [30 trials](benchmarks/0.3/recovery.json) used a new state directory, two durable runs and one ephemeral run in alternating order. Wall time includes CLI launch, subprocesses, JSON receipt and exit. Growth is the change in logical file sizes after closing the journal.

| Case | Median ms | p95 ms | Median growth KiB |
|---|---:|---:|---:|
| Ephemeral success | 31.96 | 35.21 | 0 |
| First durable success | 132.63 | 152.98 | 360 |
| Next durable success | 102.79 | 116.91 | 328 |
| One reviewer fails | 80.38 | 89.66 | 132 |
| Retry reviewer and join | 78.52 | 89.90 | 200 |

The median paired cost of journalling was **100.13 ms** on first use and **70.44 ms** with an existing journal. Each trial then failed one reviewer, changed the input, made the successful reviewer fail if repeated and retried the failed reviewer. Retry time excludes the failed invocation. The join always saw the saved input. The [separate storage comparison](../benchmarks/storage/README.md) measures isolated commits and reopen costs for SQLite and redb.

### File transfer and selective retry

The [media benchmark](../scripts/bench_media.py) used a real PNG, a two-second silent PCM WAV and a generated twelve-second 1280×720 MPEG-4 test clip. The workflow reads each file, passes it through a shell and writes the result. FFmpeg decoded the output. SHA-256 matched the source. A second run failed on the existing destination. We deleted both files and retried only its failed writer. The hashes still matched. Both run histories were forgotten and the private copies were gone.

| File | Bytes | Fresh ms | Peak MiB | Retry ms |
|---|---:|---:|---:|---:|
| PNG | 78,535 | 108.67 | 7.98 | 47.63 |
| WAV | 192,044 | 91.47 | 7.91 | 45.47 |
| MP4 | 20,610,388 | 136.77 | 7.97 | 62.22 |

These are [individual observations](benchmarks/0.3/media.json). The timer includes launch, journal and file syncs. It excludes fixture generation, decoding and comparison. Peak RSS is the OS high-water mark from `wait4`. Run `python3 scripts/bench_media.py` with Python 3.11 or later and FFmpeg on PATH. A separate conversion test used a 5,024,261-byte fast-start MP4. Stopping FFmpeg after one frame closed stdin early. The [documented filter](workflows.md#text-json-and-files) consumed the whole stream and wrote one decodable 168,725-byte PNG.

### Changes driven by the checks

The first architecture review examined how file validation, immutable plans, run state and rendering fit together. The final review exercised those boundaries through both interfaces. In particular, all deserialisation paths now reject ordinal task tags, saves check draft validity, a geometry edit can reuse validation, and a late observed exit cannot publish after the deadline. A parallel spawn stress test on macOS caught descriptors inherited by sibling processes. Serialising pipe creation and spawn fixed that race while keeping execution parallel.

In 0.3 a missing brace could expose a literal redirect to the shell and truncate a destination. The [editor tests](../src/ui/tests.rs) now cover both a new shell’s prefilled reference and a hand-typed replacement for an existing command. Both reject the typo before the graph changes. A closed pipe exposed a silent buffered write failure. The CLI now flushes and reports errors. Equivalent spellings of a prospective macOS destination also exposed a collision. Preflight checks those spellings before launch. A recovery test caught stale evidence being accepted after a publication. Resolution now compares writer evidence with the committed bytes.

The [0.2 measurements](benchmarks/0.2/) remain available. For 0.1, [standard](benchmarks/diamond.json), [double pitch](benchmarks/retina.json) and [single-node](benchmarks/single.json) results remain available. A [controlled comparison](benchmarks/comparison.json) used the median of three 80-move trials per variant while streaming. At double pitch, clipping uploads to the visible graph cut p95 from 9.10 to 6.50 ms. Streaming compression cut it again to 5.58 ms. CPU went from 50.3% through 33.1% to 27.5%. That last change increased traffic from 1.61 to 1.82 MB/s, still below the original 2.24 MB/s. The variants were `4bc8144`, `d9ae2e8` and `7efb3db`. A separate queued-motion test led to processing each gesture event but drawing only the newest preview in a burst.

## Limits

No physical handset, cellular connection or model quality assessment was involved. The simulator and OpenSSH checks were separate. A terminal that never forwards taps needs keyboard input. Dense layouts can obscure wires. The inspector and wiring menus show endpoint names. A writer ignoring advisory locks can race a save. Commands inherit user permissions. A process that leaves its group can escape cleanup. A failed or interrupted command may have changed the outside world. See [the execution contract](workflows.md) and [recovery guide](recovery.md) before repeating it.

## Conditional execution, repetition and file management

The [control-flow design](control-flow.md) separates safety from progress. Run
`./formal/check --traces` to see why each deliberate mutation fails.
The new checks are compositional. They share assumptions about atomic commits
and immutable data. None models all operating system and provider behaviors.

- [Selection and joins](../formal/branch/README.md) check ranking, branch activation, completion order and selective repair.
- [Iterations](../formal/iteration/README.md) check round and attempt provenance, persisted choices, limits, owner loss and recovery.
- [Repeated compensation](../formal/iteration_undo/README.md) checks the order of hooks and the consequences of uncertain effects.
- [Workflow files](../formal/browser/README.md) checks conflicts, draft loss and the conditions required for rename recovery.
