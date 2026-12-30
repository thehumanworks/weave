"""Replay real agent pipes through Weave. Only --record runs native agents.

The default test needs only Python 3 and Git. Recording needs asciinema 2.4.0
and signed-in tools. Inspect fresh tapes in a private directory before sharing.
"""
import argparse
import json
import os
from pathlib import Path
import selectors
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

from providers import BASE_ARGS

HERE = Path(__file__).resolve().parent
MODELS = {"claude": "claude-opus-5-6", "codex": "gpt-6.2-sol", "pi": "openai-codex/gpt-6.2-sol:low"}
PATCH = "def average(values):\n    return sum(values) / len(values) if values else None\n"


def check_recorded_argv(tool, argv, recorded):
    # Old captures retain the policy flags used when they were recorded.
    # Only their headers may carry these flags. Check today's invocation exactly.
    legacy = {
        "claude": ["--print", "--safe-mode", "--restricted", "--strict-mcp-config",
                   "--permission-prompts", "none", "--tools", "", "--no-session-persistence"],
        "codex": ["exec", "--sandbox", "read-only", "--ephemeral", "--color", "never",
                  "--skip-git-repo-check", "--no-read-memories", "--no-subagents",
                  "--web-search", "disabled"],
        "pi": ["--print", "--no-session", "--no-tools", "--no-extensions", "--no-mcp",
               "--no-skills", "--no-prompt-templates", "--no-context-files", "--no-approve", "--offline"],
    }
    base = BASE_ARGS[tool]
    assert argv[:len(base)] == base
    assert recorded in ([tool, *argv], [tool, *legacy[tool], *argv[len(base):]])


def capture(path, tool, argv, data, env):
    from asciinema.asciicast.v2 import writer

    exe = env["REAL_" + tool.upper()]
    reject = path.stem == "claude-1"
    local = reject or path.stem in ("claude-3", "pi-2")
    if local:
        # The initial 400 is intentional. A second local response requires
        # explicit opt-in after a failed provider call.
        from http.server import HTTPServer
        from threading import Thread
        from providers import Provider, reset, isolated_env
        home = Path.cwd().parent / path.stem
        home.mkdir(mode=0o700, exist_ok=True)
        server = HTTPServer(("127.0.0.1", 0), Provider)
        reset(server, home, "claude" if reject else None, kept="codex")
        server.answers["claude"] = ("stats.py:2 raises ZeroDivisionError for an empty list. "
                                     "Check the length first and raise a clear ValueError.")
        server.answers["pi"] = ("1. stats.py:2 divides by zero for average([]). Define the empty-input contract "
                                "and test it. 2. For iterators, count while summing or require a sized collection.")
        Thread(target=server.serve_forever, daemon=True).start()
        env = isolated_env(home, server.server_port)
    cmd = [exe, *argv]
    if local and tool == "claude":
        cmd.insert(1, "--bare")
    if local and tool == "pi":
        cmd[cmd.index("--model") + 1] = "fixture/local"
    # No PTY here. A PTY would change EOF, buffering, line endings and stderr.
    started = time.monotonic()
    events = []
    with subprocess.Popen(cmd, env=env, stdin=-1, stdout=-1, stderr=-1) as proc, selectors.DefaultSelector() as poll:
        proc.stdin.write(data)
        proc.stdin.close()
        poll.register(proc.stdout, selectors.EVENT_READ, sys.stdout.buffer)
        poll.register(proc.stderr, selectors.EVENT_READ, sys.stderr.buffer)
        while poll.get_map():
            for key, _ in poll.select():
                chunk = os.read(key.fd, 8192)
                if not chunk:
                    poll.unregister(key.fd)
                    continue
                events.append((time.monotonic() - started, key.data, chunk))
                key.data.write(chunk)
                key.data.flush()
        code = proc.wait()
        elapsed = time.monotonic() - started
    if local:
        server.shutdown()
        server.server_close()
        assert set(server.requests) == {tool}
        assert server.seen[tool][-1] == data.decode()
    source = "loopback-400" if reject else "loopback-200" if local else "live"
    meta = {"argv": [tool, *argv], "exit": code, "source": source}
    # Keep stderr separate. Codex logs paths, session IDs and account-specific
    # settings there. Only keep its public interface markers.
    diagnostics = b"".join(b for _, stream, b in events if stream is sys.stderr.buffer)
    if tool == "codex":
        diagnostics = b"".join(line for line in diagnostics.splitlines(True)
                               if line.startswith((b"OpenAI Codex v", b"model: ", b"sandbox: "))
                               or line.strip() in (b"user", b"codex", b"tokens used"))
    meta["stderr"] = diagnostics.decode()
    with writer(str(path), metadata=meta, width=100, height=30) as cast:
        cast.write_stdin(0, data)
        for stamp, stream, chunk in events:
            if stream is sys.stdout.buffer:
                cast.write_stdout(stamp, chunk)
        cast.write_marker(elapsed)
    return code


def intercept(tool, argv):
    data = sys.stdin.buffer.read()
    attempt = int(os.environ["WEAVE_ATTEMPT"])
    name = f"{tool}-{attempt}"
    # One receipt per child launch, even when two launches have identical inputs.
    Path("calls", name).touch(exist_ok=False)
    if "RECORD_INTO" in os.environ:
        env = os.environ.copy()
        env["PATH"] = env["PATH"].split(os.pathsep, 1)[1]
        return capture(Path(env["RECORD_INTO"]) / f"{name}.cast", tool, argv, data, env)

    # Closed replay. Missing tapes and changed inputs can never call a provider.
    tape = HERE / "recordings" / f"{name}.cast"
    meta, *events = map(json.loads, tape.read_bytes().splitlines())
    assert meta["version"] == 2, name
    check_recorded_argv(tool, argv, meta["argv"])
    assert data == "".join(v for _, k, v in events if k == "i").encode(), name
    assert events[-1][1] == "m"
    speed = float(os.environ["PLAYBACK_SPEED"])
    start = time.monotonic()
    sys.stderr.write(meta["stderr"])
    for timestamp, channel, value in events:
        if speed:
            time.sleep(max(0, start + timestamp / speed - time.monotonic()))
        if channel == "o":
            sys.stdout.buffer.write(value.encode())
            sys.stdout.buffer.flush()
    return meta["exit"]


def install_review(work, shim):
    graph = json.loads((HERE.parent / "examples/review.json").read_bytes())
    for node in graph["nodes"][1:]:
        name = node["id"]
        node["task"]["model"] = MODELS[name]
        node["task"]["prompt"] += " Use only the supplied data. Do not use tools. Keep the reply under 70 words."
        script = shim / name
        prefix = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--intercept", name])
        script.write_text('#!/bin/sh\nexec ' + prefix + ' "$@"\n')
        script.chmod(0o700)
    (work / "review.json").write_text(json.dumps(graph))


def exercise(args, root):
    work = root / "work"
    work.mkdir()
    (work / "calls").mkdir()
    shim = root / "bin"
    shim.mkdir()
    # Start from a small allowlist. Never serialize the environment.
    env = {k: v for k, v in os.environ.items() if k in (
        "HOME", "PATH", "LANG", "USER", "TMPDIR", "SSL_CERT_FILE", "NIX_SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS")}
    if args.record:
        dest = args.record.absolute()
        dest.mkdir(mode=0o700)
        env["RECORD_INTO"] = str(dest)
        for name in MODELS:
            binary = shutil.which(getattr(args, name))
            if not binary:
                raise SystemExit(f"pass --{name} /path/to/{name}")
            env["REAL_" + name.upper()] = str(Path(binary).absolute())
    else:
        env["HOME"] = str(root)
    env.update(PATH=str(shim) + os.pathsep + env["PATH"], GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL="/dev/null", GIT_DEFAULT_HASH="sha1", WEAVE_STATE_DIR=str(root / "state"),
               PLAYBACK_SPEED=str(args.speed))
    install_review(work, shim)

    def run(*cmd, code=(0,)):
        result = subprocess.run(cmd, cwd=work, env=env, stdout=-1, timeout=180)
        assert result.returncode in code, (cmd[:2], result.returncode, "inspect recording directory")
        return result.stdout

    def stage(text):
        (work / "stats.py").write_text(text)
        run("git", "add", "stats.py")

    weave = args.weave.resolve()
    run("git", "init", "-q")
    stage(PATCH.replace(" if values else None", ""))
    failed = json.loads(run(weave, "run", "review.json", "--json", code=(1,)))
    steps = failed["nodes"]
    assert "fixture rejection" in steps["claude"]["error"]
    assert steps["codex"]["status"] == "succeeded" and steps["pi"]["status"] == "blocked"
    assert set(p.name for p in (work / "calls").iterdir()) == {"claude-1", "codex-1"}
    stage(PATCH)
    assert run("git", "diff", "--staged").decode() != steps["diff"]["output"]
    directory = dest if args.record else HERE / "recordings"
    run_id = failed["run_id"]
    previous = failed
    for step in ("claude", "claude", "pi"):
        if previous["success"]:
            break
        if previous["nodes"][step]["status"] == "succeeded":
            continue
        assert previous["nodes"][step]["status"] == "failed"
        if args.record and not args.local_repair and (step == "pi" or previous["nodes"][step]["attempt"] > 1):
            raise SystemExit("Provider failed. Private tapes saved. No more calls.")
        preview = json.loads(run(weave, "retry", run_id, "--from", step, "--dry-run", "--json"))
        assert preview["commands"][step]["kind"] == step
        assert preview["commands"][step]["model"] == MODELS[step]
        result = json.loads(run(weave, "retry", run_id, "--from", step, "--json", code=(0, 1)))
        assert result["run_id"] == run_id
        for name, record in previous["nodes"].items():
            if record["status"] == "succeeded":
                assert result["nodes"][name] == record
        assert result["nodes"][step]["attempt"] == previous["nodes"][step]["attempt"] + 1
        if result["nodes"]["claude"]["status"] == "failed":
            assert result["nodes"]["pi"]["status"] == "blocked" and not (work / "calls/pi-1").exists()
        previous = result
    assert previous["success"]
    assert {p.name for p in (work / "calls").iterdir()} == {p.stem for p in directory.glob("*.cast")}
    finished = {}
    for event in json.loads(run(weave, "show", run_id, "--history", "--json")):
        record = event["record"]
        if event["step"] in MODELS and record["status"] in ("failed", "succeeded"):
            key = f"{event['step']}-{record['attempt']}"
            assert key not in finished
            finished[key] = record
    for tape in directory.glob("*.cast"):
        header, *events = map(json.loads, tape.read_bytes().splitlines())
        node = finished.pop(tape.stem)
        output = "".join(v for _, k, v in events if k == "o")
        if not args.record:  # During capture Weave sees unredacted diagnostics.
            assert node["stderr"] == header["stderr"]
        if header["exit"]:
            assert node["status"] == "failed" and "output" not in node
            if output and not header["stderr"]:
                assert output.strip() in node["error"]
        else:
            assert node["output"] == output
    assert not finished
    print("PASS", "recorded" if args.record else "replayed", "review failure, restage, scoped retry and Pi synthesis")


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Python assertions must be enabled")
    if sys.argv[1:2] == ["--intercept"]:
        sys.exit(intercept(sys.argv[2], sys.argv[3:]))
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, default=Path("target/debug/weave"))
    parser.add_argument("--record", type=Path, help="NEW private folder. Sends synthetic data to live providers.")
    parser.add_argument("--local-repair", action="store_true",
                        help="allow a second retry with labelled local replies if Claude or Pi is unavailable")
    parser.add_argument("--speed", type=float, default=0, help="0 skips delays, 1 uses real timing")
    for tool in MODELS:
        parser.add_argument("--" + tool, default=tool)
    with tempfile.TemporaryDirectory() as folder:
        exercise(parser.parse_args(), Path(folder))
