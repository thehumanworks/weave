"""Exercise inert listener previews, foreground consent and a single local POST."""

import argparse
import datetime as dt
import http.client
import json
import os
import re
import secrets
import select
import signal
import subprocess
import tempfile
from contextlib import closing, contextmanager
from pathlib import Path
from time import monotonic
from typing import NamedTuple

EXAMPLE = Path(__file__).resolve().parents[1] / "examples/triggers.json"
SOURCE = "report.json"
OUTPUT = "received.json"
TOKEN = secrets.token_urlsafe(32)


class Launch(NamedTuple):
    args: tuple
    approval: str

    def approved(self):
        return (*self.args, "--approve", self.approval)


def fixture(cwd):
    # Always at least five months away, including a month or year rollover.
    # No test needs a wall-clock tick or a scheduled run.
    now = dt.datetime.now(dt.timezone.utc)
    years, month = divmod(now.month - 1 + 6, 12)
    month += 1
    graph = json.loads(EXAMPLE.read_bytes())
    schedule = graph["triggers"][0]
    schedule["cron"] = f"15 7 15 {month} *"
    # Same kind and options allow testing a change of ID alone.
    graph["triggers"].append({**schedule, "id": "other"})
    graph["nodes"][1]["task"]["path"] = OUTPUT
    (cwd / SOURCE).write_text(json.dumps(graph))
    return [f"{now.year + years + i}-{month:02}-15 07:15 UTC" for i in range(3)]


def env(cwd, state=None):
    return {
        "HOME": str(cwd.parent),
        "PATH": os.defpath,
        "WEAVE_STATE_DIR": str(state or cwd.parent / "state"),
    }


def private(raw):
    if TOKEN.encode() in raw:
        raise AssertionError("listener disclosed its bearer token")
    return raw


def cli(cwd, *args, state=None, code=0):
    result = subprocess.run(
        [WEAVE, *args, "--json"], cwd=cwd, env=env(cwd, state), input=b"",
        capture_output=True, timeout=5,
    )
    private(result.stdout + result.stderr)
    assert result.returncode == code, (args[0], result.returncode, result.stderr[:200])
    return json.loads(result.stdout)


def preview(cwd, trigger="weekday", *, jobs=1, timeout=10, limit=1, state=None,
            stale=None, filename=SOURCE):
    source = cwd / filename
    original = source.read_bytes()
    selected = next(t for t in json.loads(original)["triggers"] if t["id"] == trigger)
    args = ("listen", filename, trigger, "--jobs", str(jobs), "--timeout", str(timeout),
            "--max-runs", str(limit))
    port = None
    if selected["kind"] == "webhook":
        port = 0
        args += ("--port", "0")
    state = state or cwd.parent / "state"
    fresh = not state.exists()
    plan = cli(cwd, *args, state=state)
    approval = plan["approval"]
    assert re.fullmatch(r"[0-9a-f]{64}", approval)
    assert plan["workspace"] == str(cwd) and plan["source"] == str(source)
    assert plan["jobs"] == jobs and plan["timeout"] == timeout
    assert plan["max_runs"] == limit and plan["port"] == port
    for key, value in selected.items():
        assert plan["trigger"][key] == value, key
    if stale is not None:
        assert approval != stale, "changed listener still has the earlier approval"
        denied = cli(cwd, *args, "--approve", stale, state=state, code=2)
        assert denied["error"]
    assert not fresh or not state.exists(), "preview or refusal created state"
    assert source.read_bytes() == original and not (cwd / OUTPUT).exists()
    return Launch(args, approval)


def consent(cwd):
    original = (cwd / SOURCE).read_bytes()
    approved = preview(cwd)
    assert approved == preview(cwd)
    digest = approved.approval
    preview(cwd, "other", stale=digest)
    preview(cwd, jobs=2, stale=digest)
    preview(cwd, timeout=11, stale=digest)
    preview(cwd, limit=2, stale=digest)
    preview(cwd, state=cwd.parent / "another-state", stale=digest)
    (cwd / SOURCE).rename(cwd / "moved.json")
    preview(cwd, filename="moved.json", stale=digest)
    (cwd / "moved.json").rename(cwd / SOURCE)
    # Whitespace alone changes the saved bytes without changing the graph.
    (cwd / SOURCE).write_bytes(original + b"\n")
    preview(cwd, stale=digest)
    (cwd / SOURCE).write_bytes(original)
    digest = preview(cwd).approval

    # Keep the absolute path, file, settings and state location. Only the
    # workspace directory identity changes, and the old inode is still live.
    old = cwd.rename(cwd.parent / "old")
    cwd.mkdir()
    (old / SOURCE).rename(cwd / SOURCE)
    preview(cwd, stale=digest)
    assert not (cwd.parent / "state").exists()


def ready_event(owner):
    # Also bound the wait if the listener writes a partial JSON line.
    deadline = monotonic() + 5
    raw = bytearray()
    while len(raw) < 65536:
        left = deadline - monotonic()
        assert left > 0 and select.select([owner.stdout], [], [], left)[0], "ready timed out"
        byte = owner.stdout.read(1)
        assert byte, "listener exited before ready"
        if byte == b"\n":
            return json.loads(private(raw))
        raw.extend(byte)
    raise AssertionError("oversized ready event")


@contextmanager
def foreground(cwd, launch, *, webhook=False):
    with subprocess.Popen(
        [WEAVE, *launch.approved(), "--json"], cwd=cwd, env=env(cwd), stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0,
    ) as owner:
        try:
            if webhook:
                owner.stdin.write((TOKEN + "\n").encode())
            owner.stdin.close()
            owner.stdin = None
            ready = ready_event(owner)
            assert ready["event"] == "ready"
            assert not (cwd / OUTPUT).exists()
            yield owner, ready
        finally:
            if owner.poll() is None:
                owner.kill()
                owner.wait(timeout=5)


def stopped(owner, reason, code, timeout=3):
    out, err = owner.communicate(timeout=timeout)
    private(out + err)
    assert owner.returncode == code, (reason, owner.returncode, err[:200])
    events = [json.loads(line) for line in out.splitlines()]
    assert events and events[-1]["event"] == "stopped"
    assert events[-1]["reason"] == reason


def schedule(cwd, dates):
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        with foreground(cwd, preview(cwd)) as (owner, ready):
            assert ready["next_utc"] == dates, ready["next_utc"]
            owner.send_signal(sig)
            stopped(owner, "signal", 130)
    assert not (cwd / OUTPUT).exists() and cli(cwd, "runs") == []


def changed(cwd, dates):
    approved = preview(cwd)
    source = cwd / SOURCE
    with foreground(cwd, approved) as (owner, ready):
        assert ready["next_utc"] == dates
        source.write_bytes(source.read_bytes() + b"\n")
        # One second for the idle listener plus process teardown on CI.
        stopped(owner, "changed", 2, timeout=1.5)
    renewed = preview(cwd, stale=approved.approval)
    with foreground(cwd, renewed) as (owner, ready):
        assert ready["next_utc"] == dates
        owner.terminate()
        stopped(owner, "signal", 130)
    assert not (cwd / OUTPUT).exists() and cli(cwd, "runs") == []


def webhook(cwd):
    original = (cwd / SOURCE).read_bytes()
    approved = preview(cwd, "inbox")
    # Approval by itself cannot start an unauthenticated listener.
    assert cli(cwd, *approved.approved(), code=2)["error"]
    body = {"ticket": 73, "title": "local test"}
    key = "report-73"
    with foreground(cwd, approved, webhook=True) as (owner, ready):
        address = re.fullmatch(r"http://127\.0\.0\.1:(\d+)/hooks/inbox", ready["url"])
        assert address and 0 < int(address[1]) <= 65535
        with closing(http.client.HTTPConnection("127.0.0.1", int(address[1]), timeout=5)) as client:
            client.request("POST", "/hooks/inbox", json.dumps(body).encode(), {
                "Authorization": "Bearer " + TOKEN,
                "Content-Type": "application/json",
                "Idempotency-Key": key,
            })
            with client.getresponse() as response:
                raw = private(response.read())
                assert response.status == 202, response.status
                run_id = json.loads(raw)["run_id"]
        stopped(owner, "limit", 0)
    event = {"kind": "webhook", "trigger": "inbox", "delivery_id": key, "body": body}
    assert (cwd / SOURCE).read_bytes() == original
    assert json.loads(private((cwd / OUTPUT).read_bytes())) == event
    assert [r["run_id"] for r in cli(cwd, "runs")] == [run_id]
    saved = cli(cwd, "show", run_id)
    assert saved["status"] == "succeeded"
    assert json.loads(saved["nodes"]["event"]["output"]) == event
    snapshot = cli(cwd, "show", run_id, "--workflow")
    assert snapshot["nodes"][0]["task"]["value"] == event
    for path in (cwd.parent / "state").rglob("*"):
        if path.is_file():
            private(path.read_bytes())


def main():
    global WEAVE
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    WEAVE = parser.parse_args().weave.resolve(strict=True)
    for check in (consent, schedule, changed, webhook):
        with tempfile.TemporaryDirectory(prefix="weave-start-") as folder:
            cwd = Path(folder).resolve() / "work"
            cwd.mkdir()
            dates = fixture(cwd)
            if check in (schedule, changed):
                check(cwd, dates)
            else:
                check(cwd)
            print(f"PASS foreground listener {check.__name__}")


if __name__ == "__main__":
    main()
