# Review retry recordings

Run `python3 -B tests/recording.py --weave target/release/weave` for offline
replay. Use `--speed 1` for the original stdout and exit timing. Fast replay
skips waits. Both modes create a disposable Git repository, run the actual
Weave executable and change the staged file after the first failure. Every
attempt must match the current CLI launch flags and the recorded model,
output arguments and stdin. Historical headers retain the old permission
flags. Only the recorded headers may use those flags. A mismatch, missing
recording or extra launch fails the test. Replay has no
route to a live provider.

These [asciinema](https://pypi.org/project/asciinema/2.4.0/) v2 files came from
the CLI pipes of Claude Code 2.1.358, Codex CLI 0.180.0-alpha.5.1 and Pi 1.12.0.
We used a small, synthetic Python diff. Each file has a source tag, the
arguments Weave sent, exit code and filtered stderr in its header. Event
`i` contains stdin, `o` contains stdout and the last marker is process exit.
Stderr is replayed up front. We omitted local account diagnostics, paths,
the personalised reset time and session information. The harness never
records environment variables, credentials or HTTP headers.

| Recording | What actually happened |
|---|---|
| [claude-1](claude-1.cast) | The local HTTP fixture deliberately returned 400. The CLI printed an error on **stdout** and exited 1. |
| [codex-1](codex-1.cast) | A live response identified division by zero and an iterator edge case. |
| [claude-2](claude-2.cast) | The signed-in CLI reported a weekly usage limit on stdout and exited 1. Pi stayed blocked. |
| [claude-3](claude-3.cast) | The CLI consumed a scripted local reply and returned a successful review. |
| [pi-1](pi-1.cast) | Pi received both reviews. Its provider sign-in had expired. It wrote the error to **stderr** and exited 1. |
| [pi-2](pi-2.cast) | Only Pi retried. The CLI consumed a scripted local reply and printed the synthesis. |

The sequence combines captures from several passes. Earlier calls were
replayed while capturing later repairs. The three attempts tagged
`live` include only **one** successful live inference. For local replies
Claude gets an extra `--bare` and Pi uses `fixture/local` in a disposable
home. These changes are confined to the recorder. Weave always uses the
explicit model and executable from the workflow and PATH.

## Watch and repeat the editor test

The [editor test](../record_editor.py) drives a 96 × 27 PTY through the same
retries. It checks the rendered diagnostics, retained results and final attempt
counts. The default test needs only Python, pyte, Git and Weave. For a paced
screen recording install asciinema 2.4.0 in the same Python environment, then
choose a new output path. This mode replays the captured replies at six times
their original speed. It records terminal updates and keystrokes, with captions
in the header. Neither mode contacts a provider.

```sh
python3 -B tests/record_editor.py --weave target/release/weave --cast review.cast
asciinema play review.cast
```

Add `--listing` to [record_editor.py](../record_editor.py) to capture a
second, independent demonstration. It builds a pair of shell nodes in a
fresh terminal, connects them, verifies the exact bytes in `test.txt` and
opens the I/O and Data help pages. It makes no model requests.

```sh
python3 -B tests/record_editor.py --weave target/release/weave --listing --cast listing.cast
```

## Refresh intentionally

Recording is separate from the normal suite. It calls real providers,
sends the synthetic prompt and consumes account quota. Use Python with
`asciinema==2.4.0`, a fresh private destination outside the checkout and
signed-in native CLIs.

```sh
python3 -B tests/recording.py --weave target/release/weave \
  --record /path/to/new-directory \
  --claude /path/to/claude --codex /path/to/codex --pi /path/to/pi
```

The first Claude rejection always uses the local fixture. The next Claude
call, Codex review and Pi synthesis use the configured services. Add
`--local-repair` to allow a labelled local reply on a further retry when
Claude or Pi is unavailable. Review every new file for private diagnostics
before sharing. The editor regression expects these six outcomes. Keep a
capture with different outcomes separate or update the assertions, captions
and provenance table together.
