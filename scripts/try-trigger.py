#!/usr/bin/env python3
"""Try one local webhook with an isolated copy of examples/triggers.json.

Type RUN at a terminal to send a sample ticket. Enter or Ctrl+C cancels.
The workflow copy, one-use credential and local history disappear on exit.
"""
import argparse
import hashlib
import http.client
import json
import os
import re
import secrets
import shutil
import signal
import subprocess
import sys
import tempfile
from contextlib import closing
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Only this bundled JSON input → JSON output example can run here.
EXAMPLE_SHA = "ac2a381495b8515d615756e16fe603ece91f5304e9e442d116e3dc5653395238"
SOURCE = "report.json"
ORIGIN = {"kind": "webhook", "id": "inbox", "input": "event"}
BODY = {"ticket": 73, "title": "Review a report"}
KEY = "demo-73"
ROUTE = "/hooks/inbox"


def post(url, token):
    address = re.fullmatch(r"http://127\.0\.0\.1:([0-9]{1,5})" + ROUTE, url)
    if not address or not 1 <= int(address[1]) <= 65535:
        sys.exit("Expected a local inbox. No ticket sent.")
    with closing(http.client.HTTPConnection("127.0.0.1", int(address[1]), timeout=5)) as client:
        client.request("POST", ROUTE, json.dumps(BODY).encode(), {
            "Authorization": "Bearer " + token,
            "Content-Type": "application/json",
            "Idempotency-Key": KEY,
        })
        with client.getresponse() as reply:
            if reply.status != 202:
                sys.exit(f"Delivery declined (HTTP {reply.status}).")
            return json.load(reply)["run_id"]


def deadline(*_):
    raise TimeoutError


def deliver(command, cwd, env):
    token = secrets.token_urlsafe(32)
    with subprocess.Popen(command, cwd=cwd, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as listener:
        try:
            signal.alarm(20)
            listener.stdin.write((token + "\n").encode())
            listener.stdin.close()
            ready = json.loads(listener.stdout.readline(4096))
            if ready["event"] != "ready" or ready["trigger"] != "inbox":
                sys.exit("Unexpected listener. No ticket sent.")
            run = post(ready["url"], token)
            if listener.wait(timeout=12) or not re.fullmatch("[0-9a-f]{16}", run):
                sys.exit("Could not confirm delivery.")
            return run
        finally:
            signal.alarm(0)
            if listener.poll() is None:
                listener.terminate()
                try:
                    listener.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    listener.kill()


def demo(weave, cwd):
    state = cwd / "state"
    env = {"WEAVE_STATE_DIR": str(state), "HOME": str(cwd), "PATH": os.defpath}

    def inspect(*args):
        return json.loads(subprocess.check_output(
            [weave, *args, "--json"], cwd=cwd, env=env, timeout=8, stdin=subprocess.DEVNULL))

    original = (ROOT / "examples/triggers.json").read_bytes()
    if hashlib.sha256(original).hexdigest() != EXAMPLE_SHA:
        sys.exit("Example changed. Use the original bundled triggers.json.")
    source = cwd / SOURCE
    source.write_bytes(original)
    args = ["listen", SOURCE, "inbox", "--port", "0", "--max-runs", "1", "--jobs", "1", "--timeout", "10"]
    plan = inspect(*args)
    expected = {"workspace": str(cwd), "source": str(source), "state": str(state),
                "snapshot": EXAMPLE_SHA, "trigger": ORIGIN, "route": ROUTE, "port": 0,
                "max_runs": 1, "jobs": 1, "timeout": 10, "steps": 2, "effects": {}}
    if any(plan.get(k) != v for k, v in expected.items()) or not re.fullmatch("[0-9a-f]{64}", plan["approval"]):
        sys.exit("Preview differs from the demo. Nothing armed.")

    print("Temporary report.json\nJSON event → received\n127.0.0.1 · 1 run\nPOST /hooks/inbox")
    print("Ticket 73 · sample 42")
    print(BODY["title"])
    print("1 job · 10 s limit\nHistory auto-deleted")
    if input("Type RUN to send: ").strip() != "RUN":
        print("No ticket sent.")
        return
    run = deliver([weave, *args, "--json", "--approve", plan["approval"]], cwd, env)
    saved = inspect("show", run)
    event = {"kind": "webhook", "trigger": "inbox", "delivery_id": KEY, "body": BODY}
    if (saved["status"] != "succeeded" or saved["trigger"] != ORIGIN or saved["run_id"] != run
            or any(json.loads(saved["nodes"][node]["output"]) != event for node in ("event", "received"))
            or source.read_bytes() != original):
        sys.exit("Saved result differs from the demo.")
    print(f"\nRun succeeded\n{run}\nDelivery  {KEY}\nReceived  ticket 73\nFile kept ticket 42")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    bundled = ROOT / "bin/weave"
    parser.add_argument("--weave", type=Path, metavar="PATH",
                        default=bundled if bundled.is_file() else shutil.which("weave"),
                        help="trusted executable, e.g. target/debug/weave (default bin/weave or PATH)")
    weave = parser.parse_args().weave
    if not weave or not weave.is_file() or not os.access(weave, os.X_OK):
        parser.error("select a trusted Weave executable with --weave PATH")
    if not sys.stdin.isatty() or not sys.stdout.isatty() or "WEAVE_RUN_ID" in os.environ:
        sys.exit("Run this demo directly in a terminal.")
    # Closing an SSH session should also unwind the listener and temporary files.
    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, signal.default_int_handler)
    signal.signal(signal.SIGALRM, deadline)
    with tempfile.TemporaryDirectory(prefix="weave-demo-") as scratch:
        demo(weave.resolve(), Path(scratch).resolve())
    print("Demo files removed.")


if __name__ == "__main__":
    try:
        main()
    except (KeyboardInterrupt, EOFError):
        sys.exit("\nDemo cancelled.")
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError, http.client.HTTPException):
        sys.exit("Demo stopped. Check that your local Weave supports 'listen'.")
