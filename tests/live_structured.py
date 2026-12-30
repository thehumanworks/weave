"""One opt-in, synthetic request per agent. Offline replay needs no account.

The only recordable reply is the exact two-field fixture or a failed exit.
Never persist raw account output, stderr, local paths, headers or provider IDs.
"""
import argparse
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from recording import MODELS, check_recorded_argv
from structured_providers import ARGV, SCHEMA, SCHEMA_TEXT, graph

PROMPT = ('Classify this synthetic test. Approve only if all checks passed. '
          'Set summary to exactly "pass" or "fail". Return only the requested JSON, '
          'without Markdown, notes or tool calls.')
EVIDENCE = "3 tests passed and 1 failed."
EXPECTED = {"approved": False, "summary": "fail"}
TAPES = Path(__file__).parent / "recordings" / "live-structured"


def intercept(tool, argv, directory):
    path = Path(directory) / (tool + ".cast")
    data = sys.stdin.buffer.read()
    want = PROMPT + '\n\nInputs (JSON):\n' + json.dumps({"checks": EVIDENCE}, separators=(",", ":"))
    if tool == "pi":
        want += "\n\nReturn only one JSON object matching this JSON Schema. No Markdown or commentary.\n" + SCHEMA_TEXT
    assert data == want.encode()
    args = argv.copy()
    if tool == "codex":
        i = args.index("--output-schema") + 1
        assert json.loads(Path(args[i]).read_bytes()) == SCHEMA
        args[i] = "<schema>"
    expected = list(ARGV[tool])
    pos = len(expected) - int(tool == "codex")
    expected[pos:pos] = ["--model", MODELS[tool]]
    assert args == expected
    if "LIVE_EXECUTABLE" not in os.environ:
        meta, inp, output, end = map(json.loads, path.read_bytes().splitlines())
        assert meta["source"] == "configured-cli"
        check_recorded_argv(tool, args, meta["argv"])
        assert inp[1:] == ["i", want] and output[1] == "o" and end[1] == "m"
        sys.stdout.buffer.write(output[2].encode())
        return meta["exit"]

    from asciinema.asciicast.v2 import writer
    env = os.environ.copy()
    binary = env.pop("LIVE_EXECUTABLE")
    start = time.monotonic()
    p = subprocess.run([binary, *argv], env=env, input=data, capture_output=True, timeout=90)
    elapsed = time.monotonic() - start
    # Redact all error bodies. Successful replies must exactly match the
    # synthetic fixture. Limit the Claude envelope to fields Weave checks.
    safe = ""
    if p.returncode == 0:
        try:
            reply = json.loads(p.stdout)
            if tool == "claude":
                keep = {k: reply[k] for k in ("type", "subtype", "is_error", "structured_output")}
                reply = keep["structured_output"]
                assert keep["type"] == "result" and keep["subtype"] == "success"
                assert keep["is_error"] is False
            assert reply == EXPECTED and type(reply["approved"]) is bool
            safe = json.dumps(keep if tool == "claude" else reply, separators=(",", ":")) + "\n"
        except Exception:
            return 125
    else:
        # Weave's structured adapters suppress diagnostics. Do the same in
        # the tape and keep only an allowlisted failure category.
        text = (p.stdout + p.stderr).lower()
        categories = {"authentication": (b"sign in", b"log in", b"auth", b"401", b"login"),
                      "access": (b"403", b"access denied", b"not available"),
                      "quota": (b"limit", b"quota", b"429", b"balance")}
        category = next((name for name, words in categories.items() if any(w in text for w in words)), "other")
    meta = {"source": "configured-cli", "argv": [tool, *args], "exit": p.returncode}
    if p.returncode:
        meta["category"] = category
    with writer(str(path), metadata=meta, width=80, height=24) as cast:
        cast.write_stdin(0, want)
        # Emit a fixed placeholder line for an omitted error stream.
        cast.write_stdout(elapsed, safe or "\n")
        cast.write_marker(elapsed)
    sys.stdout.buffer.write(p.stdout)
    return p.returncode


def exercise(binary, root, tool, capture):
    work = root / tool
    work.mkdir()
    shim = work / "bin"
    shim.mkdir()
    path = work / "example.json"
    trial = graph(tool, EVIDENCE)
    trial["nodes"][1]["task"].update(prompt=PROMPT, model=MODELS[tool], timeout_ms=100000)
    path.write_text(json.dumps(trial))
    tapes = capture if capture else TAPES
    entry = shim / tool
    command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--intercept", tool, str(tapes)])
    entry.write_text(f'#!/bin/sh\nexec {command} "$@"\n')
    entry.chmod(0o700)
    env = {"PATH": str(shim), "WEAVE_STATE_DIR": str(work / "state"), "HOME": str(work)}
    if capture:
        keep = ("HOME", "LANG", "USER", "TMPDIR", "SSL_CERT_FILE", "NIX_SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS")
        env.update((k, os.environ[k]) for k in keep if k in os.environ)
        env.update(PATH=str(shim) + os.pathsep + os.environ["PATH"], LIVE_EXECUTABLE=shutil.which(tool))
    p = subprocess.run([binary, "run", path, "--ephemeral", "--json"], cwd=work, env=env,
                       capture_output=True, timeout=120)
    tape = tapes / (tool + ".cast")
    assert tape.exists(), f"{tool} did not produce a recordable, allowlisted reply"
    meta = json.loads(tape.read_bytes().splitlines()[0])
    nodes = json.loads(p.stdout)["nodes"]
    if meta["exit"] == 0:
        assert p.returncode == 0 and json.loads(nodes["review"]["output"]) == EXPECTED
        assert nodes["route"]["decision"]["selected"] == ["false"]
        assert json.loads((work / "revise.json").read_bytes()) == EXPECTED
        assert not (work / "release.json").exists()
        print("PASS", tool, "validated and routed false")
    else:
        assert p.returncode == 1 and nodes["review"]["status"] == "failed"
        assert all(nodes[k]["status"] == "blocked" for k in ("route", "release", "revise"))
        print("PASS", tool, "exit", meta["exit"], meta["category"], "failure blocked downstream")


if __name__ == "__main__":
    if not __debug__:
        sys.exit("assertions required")
    if sys.argv[1:2] == ["--intercept"]:
        sys.exit(intercept(sys.argv[2], sys.argv[4:], sys.argv[3]))
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    parser.add_argument("--record", type=Path, help="NEW folder. Sends a synthetic request via each configured CLI.")
    args = parser.parse_args()
    if args.record:
        args.record = args.record.resolve()
        args.record.mkdir(mode=0o700)
    for agent in MODELS:
        with tempfile.TemporaryDirectory() as name:
            exercise(args.weave.resolve(), Path(name), agent, args.record)

