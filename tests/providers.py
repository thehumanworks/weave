"""Exercise examples/review.json and scoped retries through three native CLIs, offline.

macOS, Python 3.10+, Apple Git. Build first with cargo build, then run
    python3 tests/providers.py
For a version-manager shim, pass the native executable instead. For example
    python3 tests/providers.py --pi ~/.local/share/mise/installs/pi/latest/pi/pi
With pyte installed, add --editor to exercise both review orders and a failed
rerun in the same terminal session using a graph started on a phone-size PTY.

The model service returns fixed responses. A macOS sandbox limits outbound
connections to its port and writes to the fixture. Claude also gets --bare
to prevent keychain access. No credentials, repository or user config required.
"""

import argparse
import json
import shlex
import shutil
import subprocess
import sys
import tempfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Barrier, BrokenBarrierError, Event, Thread

ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "examples/review.json"
ENDPOINTS = {"/v1/messages": "claude", "/v1/responses": "codex", "/v1/chat/completions": "pi"}
ANSWERS = {"claude": "Claude says “α” $(false)", "codex": "Codex says 'β'\nline two", "pi": "Merged ✓"}

BASE_ARGS = {
    "claude": ["--print", "--no-session-persistence"],
    "codex": ["exec", "--ephemeral", "--color", "never", "--skip-git-repo-check"],
    "pi": ["--print", "--no-session"],
}


def events(tool, model, text, *, limited=False, structured=False):
    """One assistant turn in Anthropic Messages, Responses or Chat Completions SSE."""
    if tool == "claude":
        yield {
            "type": "message_start",
            "message": {
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "model": model,
                "content": [],
                "usage": {"input_tokens": 1, "output_tokens": 0},
            },
        }
        if structured:
            block = {"type": "tool_use", "id": "toolu_1", "name": "StructuredOutput", "input": {}}
            delta = {"type": "input_json_delta", "partial_json": text}
        else:
            block = {"type": "text", "text": ""}
            delta = {"type": "text_delta", "text": text}
        yield {"type": "content_block_start", "index": 0, "content_block": block}
        yield {"type": "content_block_delta", "index": 0, "delta": delta}
        yield {"type": "content_block_stop", "index": 0}
        yield {
            "type": "message_delta",
            "delta": {"stop_reason": "tool_use" if structured else "end_turn"},
            "usage": {"output_tokens": 1},
        }
        yield {"type": "message_stop"}
    elif tool == "codex":
        msg = {
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": [{"type": "output_text", "text": text, "annotations": []}],
        }
        yield {
            "type": "response.created",
            "response": {"id": "resp_1", "status": "in_progress", "output": []},
        }
        yield {"type": "response.output_item.done", "output_index": 0, "item": msg}
        yield {
            "type": "response.completed",
            "response": {"id": "resp_1", "status": "completed", "output": [msg]},
        }
    else:
        stop = "length" if limited else "stop"
        for delta, reason in [({"role": "assistant", "content": text}, None), ({}, stop)]:
            yield {
                "id": "chatcmpl_1",
                "object": "chat.completion.chunk",
                "created": 1,
                "model": model,
                "choices": [{"index": 0, "delta": delta, "finish_reason": reason}],
            }


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        tool = ENDPOINTS.get(self.path.partition("?")[0])
        if not tool:
            return self.send_error(404)
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.reply(tool, body)

    def reply(self, tool, body):
        messages = body["input" if tool == "codex" else "messages"]
        user = next(m for m in reversed(messages) if m.get("role") == "user")
        self.server.seen[tool].append(user["content"][-1]["text"])
        self.server.requests.append(tool)
        # A leaked sibling stdin writer prevents EOF. Let the peer finish
        # immediately so the test can report the descriptor instead of timing out.
        if self.server.inherited.exists():
            self.server.reviewers.abort()
            self.server.release.set()
        # Force concurrency to be observable without relying on elapsed time.
        if not self.server.reject and tool != "pi" and len(self.server.seen[tool]) == 1:
            try:
                self.server.reviewers.wait(timeout=10)
            except BrokenBarrierError:
                pass  # The main test reports the failure after collecting diagnostics.
        if tool == self.server.hold and not self.server.release.wait(15):
            return self.send_error(408)
        if tool == self.server.reject and not self.server.limited:
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(
                b'{"type":"error","error":{"type":"invalid_request_error","message":"fixture rejection"}}'
            )
            return
        self.stream(tool, body, self.server.answers[tool], limited=self.server.limited)

    def stream(self, tool, body, text, **kwargs):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for event in events(tool, body["model"], text, **kwargs):
            if "type" in event:
                self.wfile.write(f"event: {event['type']}\n".encode())
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        if tool == "pi":
            self.wfile.write(b"data: [DONE]\n\n")


def isolated_env(home, port):
    url = f"http://127.0.0.1:{port}"
    for folder in ("work", "bin", "tmp", ".codex", ".pi/agent"):
        (home / folder).mkdir(parents=True)
    (home / ".codex/config.toml").write_text(f"""
model = "gpt-5.4"
model_provider = "fixture"
cli_auth_credentials_store = "file"
[model_providers.fixture]
name = "Fixture"
base_url = "{url}/v1"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
""")
    pi = {
        "baseUrl": url + "/v1",
        "api": "openai-completions",
        "apiKey": "dummy",
        "models": [{"id": "local"}],
    }
    (home / ".pi/agent/models.json").write_text(json.dumps({"providers": {"fixture": pi}}))
    (home / ".pi/agent/settings.json").write_text('{"defaultProvider":"fixture","defaultModel":"local"}')
    env = {
        "HOME": str(home),
        "TMPDIR": str(home / "tmp"),
        "PATH": f"{home}/bin:/Library/Developer/CommandLineTools/usr/bin:/usr/bin:/bin",
        "CODEX_HOME": str(home / ".codex"),
        "PI_CODING_AGENT_DIR": str(home / ".pi/agent"),
        "PI_OFFLINE": "1",
        "CLAUDE_CONFIG_DIR": str(home / ".claude"),
        "CLAUDE_CODE_TMPDIR": str(home / "tmp"),
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
        "ANTHROPIC_API_KEY": "dummy",
        "ANTHROPIC_BASE_URL": url,
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": "/dev/null",
    }
    return env


def isolated_clis(home, binaries, port):
    env = isolated_env(home, port)
    for name in ANSWERS:
        launcher = home / "bin" / name
        cmd = shlex.quote(str(binaries[name])) + (" --bare" if name == "claude" else "")
        launcher.write_text(f"""#!/bin/sh
set -eu -o pipefail
for fd in /dev/fd/*; do
    case "$fd" in /dev/fd/[012]) continue ;; esac
    if test -p "$fd"; then echo "{name} inherited pipe $fd" >> "$HOME/inherited"; fi
done
printf '%s\\0' "$@" >> "$HOME/{name}.argv"
rc=0
tee "$HOME/{name}.stdin" | {cmd} "$@" | tee "$HOME/{name}.stdout" || rc=$?
echo "$rc" > "$HOME/{name}.exit"
echo {name} >> "$HOME/completed"
exit "$rc"
""")
        launcher.chmod(0o700)

    files = [*binaries.values(), binaries["pi"].with_name("package.json")]
    allow = " ".join(f"(literal {json.dumps(str(p), ensure_ascii=False)})" for p in files)
    policy = f"""
(version 1)
(allow default)
(deny network*)
(allow network-outbound (remote ip "localhost:{port}"))
(deny file-read* (subpath "/Users") (subpath "/private/var/folders") (subpath "/private/tmp"))
(deny file-write*)
(allow file-read-metadata)
(allow file-read* {allow})
(allow file-read* file-write* (subpath "{home}") (literal "/dev/null"))
(deny mach-lookup (global-name "com.apple.securityd") (global-name "com.apple.SecurityServer"))
; No file watches are needed in the temporary repository.
(deny mach-lookup (global-name "com.apple.FSEvents"))
(deny process-exec (literal "/usr/bin/security"))
"""

    sandbox = ["/usr/bin/sandbox-exec", "-p", policy]

    def run(*args, check=True):
        return subprocess.run(
            [*sandbox, *args],
            cwd=home / "work",
            env=env,
            capture_output=True,
            check=check,
            timeout=45,
        )

    return run, sandbox, env


def fixture(home, binaries, port):
    run, sandbox, env = isolated_clis(home, binaries, port)
    run("git", "init", "-q")
    file = home / "work/change.txt"
    file.write_text("staged “τ” $(touch BAD) --help\n")
    run("git", "add", "change.txt")
    file.write_text("unstaged\n")
    patch = run("git", "diff", "--cached").stdout.decode()
    assert "staged “τ”" in patch and "unstaged" not in patch
    shutil.copyfile(EXAMPLE, home / "review.json")
    return run, patch, sandbox, env


def reset(server, home, reject, *, limited=False, hold=None, kept=None):
    server.reject = reject
    server.kept = kept
    server.answers = ANSWERS.copy()
    server.limited = limited
    server.hold = hold
    server.release = Event()
    server.requests = []
    server.seen = {name: [] for name in ANSWERS}
    server.reviewers = Barrier(1 if kept else 2)
    server.inherited = home / "inherited"
    server.inherited.unlink(missing_ok=True)
    (home / "completed").unlink(missing_ok=True)
    for f in [*home.glob("*.argv"), *home.glob("*.stdin"), *home.glob("*.stdout")]:
        f.unlink()


def exercise(server, home, weave, run, patch, reject, *, limited=False):
    reset(server, home, reject, limited=limited)
    sibling = {"claude": "codex", "codex": "claude"}.get(reject)
    if sibling:
        server.answers[sibling] += " (original)"
    result = run(weave, "run", home / "review.json", "--json", check=False)
    assert (result.returncode == 0) == (reject is None), (result.stdout, result.stderr)
    report = json.loads(result.stdout)
    assert report["success"] == (reject is None), report
    nodes = report["nodes"]
    assert nodes["diff"]["output"] == patch
    for name, answer in server.answers.items():
        node = nodes[name]
        if name == "pi" and reject in ("claude", "codex"):
            assert node["status"] == "blocked", node
            continue
        if name == reject:
            assert node["status"] == "failed" and node.get("output") is None, node
            if not limited:
                # Claude prints API errors to stdout. The other two use stderr.
                assert "fixture rejection" in node["error"] + node["stderr"], node
        else:
            assert node["status"] == "succeeded" and node["output"] == answer + "\n", node
    graph = json.loads((home / "review.json").read_bytes())
    check_streams(server, home, graph, patch, verbose=reject is None)
    failure = "token limit" if limited else "HTTP 400"
    print("PASS", f"{reject} {failure}" if reject else "parallel review")
    if sibling:
        retry_reviewer(server, home, weave, run, graph, patch, report, reject, sibling)


def retry_reviewer(server, home, weave, run, graph, patch, failed, reviewer, sibling):
    reset(server, home, None, kept=sibling)
    server.answers[sibling] = failed["nodes"][sibling]["output"].removesuffix("\n")
    server.answers[reviewer] += " (retry)"
    # Stage the previously unstaged edit. The retry must still see the old patch.
    tree = run("git", "write-tree").stdout.decode().strip()
    try:
        run("git", "add", "change.txt")
        assert "+unstaged" in run("git", "diff", "--cached").stdout.decode()
        result = run(weave, "retry", failed["run_id"], "--from", reviewer, "--json", check=False)
        assert result.returncode == 0, (result.stdout, result.stderr)
    finally:
        run("git", "read-tree", tree)
    assert run("git", "diff", "--cached").stdout.decode() == patch
    report = json.loads(result.stdout)
    assert report["success"] and report["run_id"] == failed["run_id"], report
    nodes = report["nodes"]
    for name in ("diff", sibling):
        assert nodes[name] == failed["nodes"][name], nodes[name]
    for name, attempt in [(reviewer, 2), ("pi", 1)]:
        assert nodes[name]["attempt"] == attempt, nodes[name]
        assert nodes[name]["output"] == server.answers[name] + "\n", nodes[name]
    assert (home / "completed").read_text().splitlines() == [reviewer, "pi"]
    assert server.requests == [reviewer, "pi"], server.requests
    check_streams(server, home, graph, patch)
    print(f"PASS retry {reviewer} on saved diff · pi received fresh {reviewer} and original {sibling}")


def check_streams(server, home, graph, patch, *, verbose=False):
    assert not server.inherited.exists(), server.inherited.read_text()
    assert not server.reviewers.broken, f"Review requests did not overlap: {server.requests}"
    assert not (home / "work/BAD").exists()
    tasks = {n["id"]: n["task"] for n in graph["nodes"]}
    for name, answer in server.answers.items():
        if name == server.kept or (name == "pi" and server.reject in ("claude", "codex")):
            assert not server.seen[name] and not (home / f"{name}.argv").exists()
            continue
        if name != server.reject:
            assert (home / f"{name}.stdout").read_bytes() == (answer + "\n").encode()
        inputs = {"diff": patch} if name != "pi" else {n: server.answers[n] + "\n" for n in ("claude", "codex")}
        envelope = json.dumps(inputs, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
        expected = tasks[name]["prompt"] + "\n\nInputs (JSON):\n" + envelope
        raw = (home / f"{name}.stdin").read_bytes()
        assert raw == expected.encode(), (name, raw)
        # A single Claude launch can make multiple internal HTTP retries on 400.
        assert set(server.seen[name]) == {expected}, server.seen[name]
        argv = (home / f"{name}.argv").read_bytes().decode().split("\0")[:-1]
        output = {"claude": ["--output-format", "text"], "codex": ["-"], "pi": []}
        assert argv == [*BASE_ARGS[name], *output[name]], argv
        if verbose:
            print(shlex.join([name, *argv]), "←", len(raw), "bytes")


def templates(server, home, weave, run, patch):
    reset(server, home, None)
    graph = json.loads(EXAMPLE.read_bytes())
    tasks = {n["id"]: n["task"] for n in graph["nodes"]}
    rule = "Review {{diff.out}} literally · 雪"
    criteria = {"ticket": 184467440737095516199, "flags": [True, False]}
    (home / "work/focus.txt").write_text("Check bounds.")
    graph["nodes"].extend([
        {"id": "rule", "task": {"kind": "text_input", "value": rule}},
        {"id": "criteria", "task": {"kind": "json_input", "value": criteria}},
        {"id": "focus", "task": {"kind": "file_input", "path": "focus.txt"}},
        {"id": "answer", "task": {"kind": "text_output", "path": "summary.txt"}},
    ])
    graph["edges"].append({"from": "pi.out", "to": "answer.in"})
    for name in ("claude", "codex"):
        tasks[name].update(template=True, prompt="{{rule.out}} {{criteria.out}}\n{{focus.out}}\n{{diff.out}}End of diff.")
        tasks[name]["inputs"].update(rule="text", criteria="json", focus="text")
        for node in ("rule", "criteria", "focus"):
            graph["edges"].append({"from": f"{node}.out", "to": f"{name}.{node}"})
    tasks["pi"].update(template=True, prompt="Compare {{claude.out}}with the other review.")
    server.answers["claude"] = "Keep {{codex.out}} literal."
    file = home / "template.json"
    file.write_text(json.dumps(graph, separators=(",", ":"), ensure_ascii=False))
    report = json.loads(run(weave, "run", file, "--json").stdout)
    assert report["success"], report
    assert (home / "work/summary.txt").read_bytes() == (server.answers["pi"] + "\n").encode()
    criteria = json.dumps(criteria, separators=(",", ":"))
    expected = f"{rule} {criteria}\nCheck bounds.\n{patch}End of diff."
    other = json.dumps({"codex": server.answers["codex"] + "\n"}, separators=(",", ":"), ensure_ascii=False)
    synthesis = "Compare Keep {{codex.out}} literal.\nwith the other review.\n\nInputs (JSON):\n" + other
    for name, text in (("claude", expected), ("codex", expected), ("pi", synthesis)):
        assert (home / f"{name}.stdin").read_bytes() == text.encode()
        assert server.seen[name] == [text], server.seen[name]
    print("PASS text, JSON, files and variables through three CLIs, no recursive expansion or duplicate inputs")


def editor(server, home, weave, patch, sandbox, env):
    from acceptance import Screen, sketch_and_extend

    path = home / "sketch.json"
    graph = sketch_and_extend(path, weave)

    def cards(text):
        # Exclude the header, toolbar and selected-node inspector.
        return "\n".join(line[:92] for line in text.splitlines()[2:-3])

    with Screen([*sandbox, weave, "edit", path, "--text"], home / "work", env) as ui:
        for first, second in [("claude", "codex"), ("codex", "claude")]:
            reset(server, home, None, hold=second)
            try:
                ui.send(b"r")
                ui.wait_for(
                    lambda t: (
                        server.inherited.exists()
                        or ("RUNNING" in t and cards(t).count("succeeded") == 2)
                    )
                )
                assert not server.inherited.exists(), server.inherited.read_text()
                assert (home / "completed").read_text().splitlines() == [first]
                assert sorted(server.requests) == ["claude", "codex"], (server.requests, ui.text())
            finally:
                server.release.set()
            ui.wait_for("Run complete · 4 succeeded")
            assert cards(ui.text()).count("succeeded") == 4, ui.text()
            assert (home / "completed").read_text().splitlines() == [first, second, "pi"]
            assert server.requests[-1] == "pi", server.requests
            check_streams(server, home, graph, patch)
            print(f"PASS editor · {first} then {second} then pi")

        reset(server, home, "claude")
        ui.send(b"r")
        ui.wait_for("claude failed · 1 blocked")
        state = cards(ui.text())
        assert state.count("succeeded") == 2 and "failed" in state and "blocked" in state, ui.text()
        check_streams(server, home, graph, patch)
        print("PASS editor · failed rerun blocks pi in the same session")
    assert json.loads(path.read_text()) == graph


def native_binaries(parser, args):
    binaries = {}
    for name in ("weave", *ANSWERS):
        command = getattr(args, name)
        path = shutil.which(command)
        if not path or Path(path).resolve().name == "mise":
            parser.error(f"pass --{name} /path/to/installed/{name} (direct executable required)")
        binaries[name] = Path(path).resolve()
    return binaries


def main():
    if sys.platform != "darwin" or not __debug__:
        sys.exit("Requires macOS sandbox-exec and Python assertions enabled.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--editor", action="store_true", help="also test the interactive editor (pyte)")
    parser.add_argument("--weave", default=ROOT / "target/debug/weave")
    for tool in ANSWERS:
        parser.add_argument("--" + tool, default=tool)
    args = parser.parse_args()
    binaries = native_binaries(parser, args)
    with (
        tempfile.TemporaryDirectory(dir="/private/tmp") as folder,
        ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server,
    ):
        home = Path(folder)
        run, patch, sandbox, env = fixture(home, binaries, server.server_port)
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            for reject in (None, *ANSWERS):
                exercise(server, home, binaries["weave"], run, patch, reject)
            # Pi 1.12.0 can exit 0 with empty stdout on a token limit.
            exercise(server, home, binaries["weave"], run, patch, "pi", limited=True)
            templates(server, home, binaries["weave"], run, patch)
            if args.editor:
                editor(server, home, binaries["weave"], patch, sandbox, env)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
