"""Exercise examples/review.json through three installed native CLIs, offline.

macOS, Python 3.10+, Apple Git. Build first with cargo build, then run
    python3 tests/providers.py
For a version-manager shim, pass the native executable instead. For example
    python3 tests/providers.py --pi ~/.local/share/mise/installs/pi/latest/pi/pi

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
from threading import Barrier, BrokenBarrierError, Thread

ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "examples/review.json"
ENDPOINTS = {"/v1/messages": "claude", "/v1/responses": "codex", "/v1/chat/completions": "pi"}
ANSWERS = {"claude": "Claude says “α” $(false)", "codex": "Codex says 'β'\nline two", "pi": "Merged ✓"}


def events(tool, model, limited):
    """One assistant turn in Anthropic Messages, Responses or Chat Completions SSE."""
    text = ANSWERS[tool]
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
        yield {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}
        yield {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}}
        yield {"type": "content_block_stop", "index": 0}
        yield {
            "type": "message_delta",
            "delta": {"stop_reason": "end_turn"},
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
        messages = body["input" if tool == "codex" else "messages"]
        user = next(m for m in reversed(messages) if m.get("role") == "user")
        self.server.seen[tool].append(user["content"][-1]["text"])
        # Force concurrency to be observable without relying on elapsed time.
        if not self.server.reject and tool != "pi" and len(self.server.seen[tool]) == 1:
            try:
                self.server.reviewers.wait(timeout=10)
            except BrokenBarrierError:
                pass  # The main test reports the failure after collecting diagnostics.
        if tool == self.server.reject and not self.server.limited:
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(
                b'{"type":"error","error":{"type":"invalid_request_error","message":"fixture rejection"}}'
            )
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for event in events(tool, body["model"], self.server.limited):
            if "type" in event:
                self.wfile.write(f"event: {event['type']}\n".encode())
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        if tool == "pi":
            self.wfile.write(b"data: [DONE]\n\n")


def fixture(home, binaries, port):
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
    for name in ANSWERS:
        launcher = home / "bin" / name
        cmd = shlex.quote(str(binaries[name])) + (" --bare" if name == "claude" else "")
        launcher.write_text(f"""#!/bin/sh
set -eu
printf '%s\\0' "$@" >> "$HOME/{name}.argv"
tee "$HOME/{name}.stdin" | {cmd} "$@"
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
(deny process-exec (literal "/usr/bin/security"))
"""

    def run(*args, check=True):
        return subprocess.run(
            ["/usr/bin/sandbox-exec", "-p", policy, *args],
            cwd=home / "work",
            env=env,
            capture_output=True,
            check=check,
            timeout=45,
        )

    run("git", "init", "-q")
    file = home / "work/change.txt"
    file.write_text("staged “τ” $(touch BAD) --help\n")
    run("git", "add", "change.txt")
    file.write_text("unstaged\n")
    patch = run("git", "diff", "--cached").stdout.decode()
    assert "staged “τ”" in patch and "unstaged" not in patch
    shutil.copyfile(EXAMPLE, home / "review.json")
    return run, patch


def exercise(server, home, weave, run, patch, reject, *, limited=False):
    server.reject = reject
    server.limited = limited
    server.seen = {name: [] for name in ANSWERS}
    server.reviewers = Barrier(2)
    for f in [*home.glob("*.argv"), *home.glob("*.stdin")]:
        f.unlink()
    result = run(weave, "run", home / "review.json", "--json", check=False)
    assert (result.returncode == 0) == (reject is None), (result.stdout, result.stderr)
    report = json.loads(result.stdout)
    assert report["success"] == (reject is None), report
    assert not server.reviewers.broken, "The two review requests did not overlap"
    nodes = report["nodes"]
    assert nodes["diff"]["output"] == patch
    assert not (home / "work/BAD").exists()
    tasks = {n["id"]: n["task"] for n in json.loads((home / "review.json").read_bytes())["nodes"]}
    for name, answer in ANSWERS.items():
        node = nodes[name]
        if name == "pi" and reject in ("claude", "codex"):
            assert node["status"] == "blocked" and not server.seen[name], node
            assert not (home / "pi.argv").exists()
            continue
        if name == reject:
            assert node["status"] == "failed" and node.get("output") is None, node
            if not limited:
                # Claude prints API errors to stdout. The other two use stderr.
                assert "fixture rejection" in node["error"] + node["stderr"], node
        else:
            assert node["status"] == "succeeded" and node["output"] == answer + "\n", node
        inputs = (
            {"diff": patch} if name != "pi" else {n: nodes[n]["output"] for n in ("claude", "codex")}
        )
        envelope = json.dumps(inputs, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
        expected = tasks[name]["prompt"] + "\n\nInputs (JSON):\n" + envelope
        raw = (home / f"{name}.stdin").read_bytes()
        assert raw == expected.encode(), (name, raw)
        # A single Claude launch can make multiple internal HTTP retries on 400.
        assert set(server.seen[name]) == {expected}, server.seen[name]
        argv = (home / f"{name}.argv").read_bytes().decode().split("\0")[:-1]
        assert argv.count("exec" if name == "codex" else "--print") == 1, argv
        if reject is None:
            print(shlex.join([name, *argv]), "←", len(raw), "bytes")
    failure = "token limit" if limited else "HTTP 400"
    print("PASS", f"{reject} {failure}" if reject else "parallel review")


def main():
    if sys.platform != "darwin" or not __debug__:
        sys.exit("Requires macOS sandbox-exec and Python assertions enabled.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", default=ROOT / "target/debug/weave")
    for tool in ANSWERS:
        parser.add_argument("--" + tool, default=tool)
    binaries = {}
    for name, command in vars(parser.parse_args()).items():
        path = shutil.which(command)
        if not path or Path(path).resolve().name == "mise":
            parser.error(f"pass --{name} /path/to/installed/{name} (direct executable required)")
        binaries[name] = Path(path).resolve()
    with (
        tempfile.TemporaryDirectory(dir="/private/tmp") as folder,
        ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server,
    ):
        home = Path(folder)
        run, patch = fixture(home, binaries, server.server_port)
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            for reject in (None, *ANSWERS):
                exercise(server, home, binaries["weave"], run, patch, reject)
            # Pi 1.12.0 can exit 0 with empty stdout on a token limit.
            exercise(server, home, binaries["weave"], run, patch, "pi", limited=True)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
