# Signed-in CLI smoke test

One synthetic example ran through Weave with the installed Claude Code
2.1.358, Codex 0.180.0-alpha.5.1 and Pi 1.12.0 commands. Only Codex returned
a live structured reply. It classified the failing test correctly and the
local If sent its whole answer to the revise output. Claude and Pi exited
1. Weave blocked the decision and both writers. Failure category tags are
coarse hints based on keywords, not confirmation of account state.

The [recorder](../../live_structured.py) saves normalized arguments,
synthetic stdin, an allowlisted result and exit timing with asciinema 2.4.
A blank line stands in for failed stdout. All stderr, account and session
metadata and temporary schema filenames are omitted. The separate
[loopback captures](../structured/README.md) exercise both successful routes
for each CLI.

Replay with Python 3.10 or newer. No network or signed-in tools are needed.

```sh
python3 -B tests/live_structured.py --weave target/release/weave
```

To recapture, install asciinema 2.4 and append `--record NEW_DIRECTORY`.
This will contact the configured providers and may consume quota. Check
the directory privately before sharing. A different answer is never copied
into a recording.
