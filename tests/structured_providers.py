"""Run structured agent → If → JSON files. Default replay needs only Weave and Python.

Use --native on macOS for real CLIs with synthetic responses. --record PATH
also captures sanitized asciinema v2 transcripts. See recordings/structured.
"""
import argparse
import json
import shlex
import subprocess
import sys
import tempfile
from http.server import ThreadingHTTPServer
from pathlib import Path
from threading import Thread

from providers import ROOT, Provider, isolated_clis, native_binaries

TAPES = Path(__file__).resolve().parent / "recordings/structured"
PROMPT = "Approve the release only if every check passed. Summarize the evidence."
SCHEMA = {
    "type": "object",
    "properties": {"approved": {"type": "boolean"}, "summary": {"type": "string"}},
    "required": ["approved", "summary"],
    "additionalProperties": False,
}
SCHEMA_TEXT = json.dumps(SCHEMA, separators=(",", ":"))
CASES = {
    "true": ("42 passed", {"approved": True, "summary": "All 42 checks passed."}),
    "false": ("41 passed, 1 failed", {"approved": False, "summary": "One check failed."}),
    "invalid": ("41 passed, 1 failed", {"approved": "false", "summary": "One check failed."}),
}
ARGV = {
    "claude": ["--print", "--safe-mode", "--restricted", "--strict-mcp-config",
               "--permission-prompts", "none", "--tools", "", "--no-session-persistence",
               "--output-format", "json", "--json-schema", SCHEMA_TEXT],
    "codex": ["exec", "--sandbox", "read-only", "--ephemeral", "--color", "never",
              "--skip-git-repo-check", "--no-read-memories", "--no-subagents",
              "--web-search", "disabled", "--output-schema", "<schema>", "-"],
    "pi": ["--print", "--no-session", "--no-tools", "--no-extensions", "--no-mcp",
           "--no-skills", "--no-prompt-templates", "--no-context-files", "--no-approve", "--offline"],
}


def graph(tool, evidence):
    return {
        "version": 1,
        "nodes": [
            {"id": "checks", "task": {"kind": "text_input", "value": evidence}},
            {"id": "review", "task": {"kind": tool, "prompt": PROMPT, "inputs": {"checks": "text"},
                                      "output_example": {"approved": False, "summary": "Reason"}}},
            {"id": "route", "task": {"kind": "decision", "mode": "if", "pointer": "/approved"}},
            {"id": "release", "task": {"kind": "json_output", "path": "release.json"}},
            {"id": "revise", "task": {"kind": "json_output", "path": "revise.json"}},
        ],
        "edges": [
            {"from": "checks.out", "to": "review.checks"},
            {"from": "review.out", "to": "route.in"},
            {"from": "route.true", "to": "release.in"},
            {"from": "route.false", "to": "revise.in"},
        ],
    }


def prompt(tool, evidence):
    text = PROMPT + '\n\nInputs (JSON):\n' + json.dumps({"checks": evidence}, separators=(",", ":"))
    if tool == "pi":
        text += "\n\nReturn only one JSON object matching this JSON Schema. No Markdown or commentary.\n" + SCHEMA_TEXT
    return text


def wire(tool, schema):
    if tool == "claude":
        return {"tool": {"name": "StructuredOutput", "input_schema": schema}}
    if tool == "codex":
        return {"text": {"format": {"type": "json_schema", "strict": True, "schema": schema}}}
    return {"prompt_schema": schema}


class Structured(Provider):
    """Inspect only the user message and the requested shape. Discard everything else."""
    def reply(self, tool, body):
        messages = body["input" if tool == "codex" else "messages"]
        user = next(m for m in reversed(messages) if m.get("role") == "user")
        text = user["content"][-1]["text"]
        if tool == "claude":
            schema, = [t["input_schema"] for t in body["tools"] if t["name"] == "StructuredOutput"]
        elif tool == "codex":
            fmt = body["text"]["format"]
            assert fmt["type"] == "json_schema" and fmt["strict"] is True
            schema = fmt["schema"]
        else:
            schema = json.loads(text.splitlines()[-1])
        self.server.requests.append((tool, text, schema))
        self.stream(tool, body, self.server.answer, structured=True)


def normalize(tool, argv, *, replay):
    if tool == "codex":
        index = argv.index("--output-schema") + 1
        path = Path(argv[index])
        if replay:
            assert path.stat().st_mode & 0o077 == 0
            assert json.loads(path.read_bytes()) == SCHEMA
        else:
            assert not path.exists(), "temporary schema survived the run"
        argv[index] = "<schema>"
    assert argv == ARGV[tool]
    return [tool, *argv]


def capture(home, server, tool, case, dest, elapsed):
    evidence, answer = CASES[case]
    data = prompt(tool, evidence)
    assert server.requests == [(tool, data, SCHEMA)], "unexpected prompt, schema or request count"
    assert not (home / "inherited").exists()
    assert (home / f"{tool}.stdin").read_bytes() == data.encode()
    assert (home / f"{tool}.exit").read_text() == "0\n"
    argv = (home / f"{tool}.argv").read_bytes().decode().split("\0")[:-1]
    argv = normalize(tool, argv, replay=False)
    stdout = (home / f"{tool}.stdout").read_bytes()
    if tool == "claude":
        # Keep the real result envelope fields used by Weave. Never export IDs,
        # usage, session metadata or the provider's other diagnostic fields.
        raw = json.loads(stdout)
        keys = ("type", "subtype", "is_error", "structured_output")
        safe = {key: raw[key] for key in keys}
        assert safe == dict(type="result", subtype="success", is_error=False, structured_output=answer)
        stdout = (json.dumps(safe, separators=(",", ":")) + "\n").encode()
    else:
        assert stdout == (server.answer + "\n").encode()
    if dest:
        from asciinema.asciicast.v2 import writer
        meta = {"source": "loopback-200", "argv": argv, "exit": 0, "request": wire(tool, server.requests[0][2])}
        with writer(str(dest / f"{tool}-{case}.cast"), metadata=meta, width=100, height=30) as cast:
            cast.write_stdin(0, data)
            cast.write_stdout(elapsed, stdout)
            cast.write_marker(elapsed)


def replay(tool, case, argv):
    tape = TAPES / f"{tool}-{case}.cast"
    meta, inp, out, end = map(json.loads, tape.read_bytes().splitlines())
    assert meta["version"] == 2 and meta["source"] == "loopback-200" and meta["request"] == wire(tool, SCHEMA)
    assert meta["argv"] == normalize(tool, argv, replay=True)
    assert inp[1] == "i" and out[1] == "o" and end[1] == "m"
    assert sys.stdin.buffer.read() == inp[2].encode()
    sys.stdout.buffer.write(out[2].encode())
    return meta["exit"]


def install_replay(home, tool, case):
    # PATH contains only our shims. A missing tape cannot reach a native CLI.
    shim = home / "bin" / tool
    command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--replay", tool, case])
    shim.write_text(f'''#!/bin/sh
echo {tool} >> "$HOME/completed"
exec {command} "$@"
''')
    shim.chmod(0o700)


def exercise(args, home, env, sandbox=(), server=None):
    work = home / "work"
    env["WEAVE_STATE_DIR"] = str(home / "state")
    path = home / "workflow.json"
    receipt = home / "completed"
    for tool in ARGV:
        for case, (evidence, answer) in CASES.items():
            if case == "invalid" and tool != "pi":
                continue  # Pi relies entirely on Weave for schema enforcement.
            path.write_text(json.dumps(graph(tool, evidence)))
            if not server:
                install_replay(home, tool, case)
            for editor in [False, True] if args.editor and case != "invalid" else [False]:
                for name in ("release.json", "revise.json"):
                    (work / name).unlink(missing_ok=True)
                receipt.unlink(missing_ok=True)
                if server:
                    (home / f"{tool}.argv").unlink(missing_ok=True)
                    server.requests = []
                    server.answer = json.dumps(answer, separators=(",", ":"))
                elapsed = run([*sandbox, args.weave], work, env, path, case, answer, editor)
                assert receipt.read_text().splitlines() == [tool]
                if server:
                    capture(home, server, tool, case, None if editor else args.record, elapsed)
                print("PASS", "native" if server else "replay", "editor" if editor else "CLI", tool, case)


def run(command, work, env, path, case, answer, editor):
    elapsed = None
    if editor:
        from acceptance import Screen

        with Screen([*command, "edit", path, "--text"], work, env) as ui:
            ui.send(b"r")
            ui.wait_for("Run complete")
    else:
        result = subprocess.run([*command, "run", path, "--json"], cwd=work, env=env,
                                capture_output=True, timeout=45)
        assert result.returncode == int(case == "invalid"), (case, result.stdout, result.stderr)
        report = json.loads(result.stdout)
        check_report(report, case, answer)
        elapsed = report["nodes"]["review"]["elapsed_ms"] / 1000
    for node, arm in (("release", "true"), ("revise", "false")):
        output = work / f"{node}.json"
        if case == arm:
            assert json.loads(output.read_bytes()) == answer
        else:
            assert not output.exists(), "inactive branch published output"
    return elapsed


def check_report(report, case, answer):
    nodes = report["nodes"]
    assert report["success"] == (case != "invalid")
    assert not nodes["review"].get("stderr")
    if case == "invalid":
        assert nodes["review"]["status"] == "failed" and "output_example" in nodes["review"]["error"]
        assert all(nodes[name]["status"] == "blocked" for name in ("route", "release", "revise"))
        return
    assert nodes["route"]["decision"]["selected"] == [case]
    active, skipped = ("release", "revise") if case == "true" else ("revise", "release")
    for name in ("review", "route", active):
        assert nodes[name]["status"] == "succeeded" and json.loads(nodes[name]["output"]) == answer
    assert nodes[skipped]["status"] == "skipped" and nodes[skipped].get("output") is None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, default=ROOT / "target/debug/weave")
    parser.add_argument("--editor", action="store_true", help="repeat valid runs through a PTY with pyte")
    parser.add_argument("--native", action="store_true", help="use installed agents and a loopback server")
    parser.add_argument("--record", type=Path, help="new directory for native loopback recordings")
    for tool in ARGV:
        parser.add_argument("--" + tool, default=tool)
    args = parser.parse_args()
    args.weave = args.weave.resolve()
    if not args.native and not args.record:
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            for name in ("bin", "work", "tmp"):
                (home / name).mkdir()
            exercise(args, home, {"HOME": str(home), "PATH": str(home / "bin"), "TMPDIR": str(home / "tmp")})
        return
    if sys.platform != "darwin":
        parser.error("Native capture needs macOS sandbox-exec")
    binaries = native_binaries(parser, args)
    if args.record:
        args.record.mkdir(mode=0o700)
    with (
        tempfile.TemporaryDirectory(dir="/private/tmp") as folder,
        ThreadingHTTPServer(("127.0.0.1", 0), Structured) as server,
    ):
        home = Path(folder)
        _, sandbox, env = isolated_clis(home, binaries, server.server_port)
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            exercise(args, home, env, sandbox, server)
        finally:
            server.shutdown()


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Python assertions must be enabled")
    if sys.argv[1:2] == ["--replay"]:
        sys.exit(replay(sys.argv[2], sys.argv[3], sys.argv[4:]))
    main()
