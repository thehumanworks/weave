# Structured review recordings

Run the [test](../../structured_providers.py) from the repository root with
a built Weave executable and Python 3.10 or newer.

```sh
python3 -B tests/structured_providers.py --weave target/debug/weave
```

Replay uses only the Python standard library. The disposable PATH contains
only replay scripts. A changed command, schema or stdin fails the run.
Add `--editor` with pyte installed to repeat the six successful reviews in
a PTY. Both modes check that the selected JSON file contains the full review
and the other file stays absent.

The seven [asciinema v2](https://pypi.org/project/asciinema/2.4.0/) files
capture **installed CLI behaviour with scripted local replies**. A release
with 42 passing checks takes the true branch. A failed check takes the false
branch. Pi also returned the string `"false"` in place of a boolean. The CLI
exited successfully, but Weave rejected that review and blocked both writers.

| Installed CLI | Request field verified on the local server | Recorded output |
| --- | --- | --- |
| Claude Code 2.1.358 | `StructuredOutput` tool input schema | Success fields and `structured_output` only |
| Codex CLI 0.180.0-alpha.5.1 | Strict JSON Schema in `text.format` | Final assistant text |
| Pi 1.12.0 | JSON Schema in the user message | Final assistant text |

The macOS sandbox permits outbound connections only to the fixture's
loopback port. The CLIs use disposable homes, dummy credentials and synthetic
inputs. Claude gets an extra `--bare` in its launcher. No external model
service participates. These checks measure transport, validation and routing.
They cannot establish how a model would classify real evidence.

The header contains Weave's arguments, the exit code and an allowlisted
projection of the schema sent to the server. The variable Codex schema file
name becomes `<schema>`. The recorder excludes headers, system messages,
session identifiers, environment and diagnostics. It stores one stdin event,
one stdout event and a marker. The last two use the elapsed review step time.
Replay skips delays.

## Refresh on macOS

Use direct executables, Python with asciinema 2.4.0 and a new private output
directory. Omit `--record` and use `--native` to check the installed tools
without writing tapes. Review fresh recordings before sharing them.

```sh
python3 -B tests/structured_providers.py --weave target/debug/weave \
  --record /path/to/new-directory \
  --claude /path/to/claude --codex /path/to/codex --pi /path/to/pi
```
