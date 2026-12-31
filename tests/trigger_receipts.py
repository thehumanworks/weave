"""Check durable foreground webhook receipts against real races and owner loss.

Two independent listeners admit one delivery once. A reply lost during a
crash, a changed body and an explicit forget must never replay its effect.
An edit or a stop during the SQLite writer wait leaves no receipt or run.
"""

import argparse
import fcntl
import http.client
import json
import os
import re
import secrets
import select
import shlex
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import ExitStack, closing, contextmanager
from pathlib import Path
from time import monotonic, sleep

OPTIONS = ("--port", "0", "--max-runs", "3", "--timeout", "20", "--jobs", "1")
FILE = Path("fixture.json")
DB = Path("state/weave.sqlite3")
TOKEN = secrets.token_urlsafe(32)
BODY = {"title": "private receipt 🧵", "records": [1, True, None]}

# Only this worker holds the connected end of the gate. EOF proves even an
# orphan has finished its effects. Closing the gate on failure releases it.
CHILD = """
import json, os, socket, sys
from pathlib import Path
run = os.environ["WEAVE_RUN_ID"]
event = json.load(sys.stdin)
with open("launches", "a") as log:
    print(json.dumps([run, event]), file=log)
print(run, end="", flush=True)
with socket.socket(socket.AF_UNIX) as conn:
    conn.settimeout(15)
    conn.connect("gate")
    if conn.recv(1) == b"+":
        Path("effect").write_text(run)
"""


@contextmanager
def workspace():
    with tempfile.TemporaryDirectory(prefix="weave-delivery-") as directory, socket.socket(socket.AF_UNIX) as gate:
        original = Path.cwd()
        try:
            # Use a relative address to fit Darwin's sockaddr_un even in long TMPDIRs.
            os.chdir(directory)
            gate.bind("gate")
            gate.listen()
            gate.settimeout(5)
            command = "exec " + shlex.join([sys.executable, "-IBc", CHILD])
            FILE.write_text(json.dumps({
                "version": 1,
                "triggers": [
                    {"id": name, "kind": "webhook", "input": "event"}
                    for name in ("inbox", "audit")
                ],
                "nodes": [
                    {"id": "event", "task": {"kind": "json_input", "value": {}}},
                    {"id": "work", "task": {
                        "kind": "shell", "command": command, "inputs": {"in": "json"},
                    }},
                ],
                "edges": [{"from": "event.out", "to": "work.in"}],
            }))
            yield gate
        finally:
            os.chdir(original)


def env():
    return {"HOME": str(Path.cwd()), "PATH": os.defpath, "WEAVE_STATE_DIR": str(DB.parent.resolve())}


def private(raw):
    if TOKEN.encode() in raw:
        raise AssertionError("listener credential disclosed")
    return raw


def cli(*args, code=0):
    result = subprocess.run([WEAVE, *args, "--json"], env=env(), stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=7)
    private(result.stdout + result.stderr)
    assert result.returncode == code, (args[0], result.returncode, result.stderr[:200])
    return json.loads(result.stdout)


@contextmanager
def listener(trigger="inbox", *, options=OPTIONS, file=FILE):
    args = ("listen", file, trigger, *options)
    approval = cli(*args)["approval"]
    assert re.fullmatch("[0-9a-f]+", approval)
    owner = subprocess.Popen([WEAVE, *args, "--json", "--approve", approval], env=env(),
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        owner.stdin.write((TOKEN + "\n").encode())
        owner.stdin.close()
        owner.stdin = None
        assert select.select([owner.stdout], [], [], 5)[0], "listener never became ready"
        ready = json.loads(private(owner.stdout.readline()))
        route = "/hooks/" + trigger
        match = re.fullmatch(r"http://127\.0\.0\.1:([0-9]+)" + route, ready["url"])
        assert ready["event"] == "ready" and match and 0 < int(match[1]) <= 65535
        yield owner, (int(match[1]), route)
    finally:
        if owner.poll() is None:
            owner.terminate()
        try:
            out, err = owner.communicate(timeout=7)
        except subprocess.TimeoutExpired:
            owner.kill()
            owner.communicate(timeout=5)
            raise
        private((out or b"") + err)


@contextmanager
def request(address, key, body=BODY):
    port, route = address
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=7)) as connection:
        connection.request("POST", route, json.dumps(body).encode(), {
            "Authorization": "Bearer " + TOKEN,
            "Content-Type": "application/json",
            "Idempotency-Key": key,
        })
        yield connection


def reply(connection):
    with connection.getresponse() as response:
        data = private(response.read())
        run = json.loads(data)["run_id"] if response.status in (200, 202) else None
        return response.status, run


def post(address, key, status, body=BODY):
    with request(address, key, body) as connection:
        actual, run = reply(connection)
        assert actual == status, (key, actual, status)
        return run


def launches():
    log = Path("launches")
    return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []


@contextmanager
def worker(gate, key, run=None, trigger="inbox"):
    child, _ = gate.accept()
    with child:
        child.settimeout(5)
        recorded, event = launches()[-1]
        assert run is None or run == recorded
        assert event == {"kind": "webhook", "trigger": trigger, "delivery_id": key, "body": BODY}
        live = cli("show", recorded)
        assert live["status"] == "running" and live["nodes"]["work"]["status"] == "running"
        assert json.loads(live["nodes"]["event"]["output"]) == event
        snapshot = cli("show", recorded, "--workflow")
        assert snapshot["nodes"][0]["task"]["value"] == event
        assert json.loads(FILE.read_bytes())["nodes"][0]["task"]["value"] == {}
        yield recorded
        child.sendall(b"+")
        assert child.recv(1) == b"" and Path("effect").read_text() == recorded


def finished(run):
    deadline = monotonic() + 5
    while (view := cli("show", run))["status"] == "running":
        assert monotonic() < deadline, "run failed to settle"
        sleep(0.01)
    assert view["status"] == "succeeded" and view["nodes"]["work"]["output"] == run


@contextmanager
def hold_writer():
    # A fresh journal must exist before Python opens it.
    assert cli("runs") == [] and not launches()
    with closing(sqlite3.connect(DB)) as db:
        db.execute("BEGIN IMMEDIATE")
        yield


def wait_for_claims(count):
    # Journal::create_for takes the run's exclusive flock before the first
    # SQLite write. Both listeners must reach the writer wait before release.
    deadline = monotonic() + 3
    while True:
        held = 0
        for lock in DB.parent.glob("*.lock"):
            if not re.fullmatch("[0-9a-f]{16}", lock.stem):
                continue
            with lock.open("rb") as probe:
                try:
                    fcntl.flock(probe, fcntl.LOCK_SH | fcntl.LOCK_NB)
                except BlockingIOError:
                    held += 1
        if held == count:
            return
        assert monotonic() < deadline, f"only {held} of {count} run owners reached SQLite"
        sleep(0.005)


def simultaneous(gate):
    with listener() as (_, first), listener() as (_, second):
        with ExitStack() as stack:
            with hold_writer():
                a = stack.enter_context(request(first, "same"))
                b = stack.enter_context(request(second, "same"))
                wait_for_claims(2)
                assert not select.select([a.sock, b.sock], [], [], 0)[0], "reply before commit"
            replies = [reply(a), reply(b)]
        run = replies[0][1]
        assert sorted(replies) == [(200, run), (202, run)], replies
        idle = first if replies[0][0] == 200 else second
        with worker(gate, "same", run):
            for address in (first, second):
                assert post(address, "same", 200) == run
                post(address, "same", 409, {"changed": True})
                post(address, "later", 429)
            assert [row["run_id"] for row in cli("runs")] == [run]
        finished(run)
        with worker(gate, "later", post(idle, "later", 202)) as later:
            assert later != run
        finished(later)
    assert [row[0] for row in launches()] == [run, later]


def lost_reply(gate):
    with listener() as (owner, address):
        # Never read this HTTP response. Commit is independently observable
        # via the child's durable intent, local CLI and a second dispatcher.
        with request(address, "lost") as pending, worker(gate, "lost") as run:
            owner.kill()
            pending.close()
            assert owner.wait(timeout=5) == -signal.SIGKILL
            orphan = cli("show", run)
            assert orphan["status"] == "interrupted"
            assert orphan["nodes"]["work"]["status"] == "unknown"
            assert not Path("effect").exists()
        # The child completed its effect after the owner's death.
    with listener() as (_, address), listener("audit") as (_, audit):
        assert post(address, "lost", 200) == run
        post(address, "next", 429)
        # Occupancy spans triggers. Deduplication only covers the selected trigger.
        post(audit, "lost", 429)
        revision = ("--revision", str(orphan["revision"]))
        cli("forget", run, *revision, code=2)
        assert cli("show", run) == orphan
        repaired = cli("resolve", run, "work", *revision, "--output", "effect")
        assert repaired["status"] == "succeeded"
        with worker(gate, "lost", post(audit, "lost", 202), trigger="audit") as other:
            assert other != run
        finished(other)
        cli("forget", run, "--revision", str(repaired["revision"]))
    # A new process and a new approval over changed source bytes still see
    # the same durable tombstone, even after the original run was removed.
    FILE.write_bytes(FILE.read_bytes() + b"\n")
    with listener() as (_, address):
        assert post(address, "lost", 200) == run
        post(address, "lost", 409, {"changed": True})
    assert [row["run_id"] for row in cli("runs")] == [other]
    assert [row[0] for row in launches()] == [run, other]


def refused(connection, statuses):
    try:
        status, _ = reply(connection)
        assert status in statuses, status
    except ConnectionError:
        pass  # A disarmed or stopped listener can also close the connection.


def commit_fault():
    # Force the first journal transaction to fail at COMMIT, after insertion.
    # A receipt saved out of band would poison the next delivery.
    assert cli("runs") == []
    with closing(sqlite3.connect(DB)) as db:
        db.executescript("""
            CREATE TABLE fault(id TEXT REFERENCES runs(run_id) DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER reject AFTER INSERT ON events WHEN NEW.action = 'create'
            BEGIN INSERT INTO fault VALUES ('absent'); END;
        """)
        with listener() as (_, address), request(address, "fault") as connection:
            refused(connection, {409, 500, 503})
        db.executescript("DROP TRIGGER reject; DROP TABLE fault;")


def before_commit(gate, mode):
    original = FILE.read_bytes()
    if mode == "fault":
        commit_fault()
    else:
        with listener() as (owner, address), ExitStack() as stack:
            with hold_writer():
                connection = stack.enter_context(request(address, mode))
                wait_for_claims(1)
                if mode == "edit":
                    FILE.write_bytes(original + b"\n")
                else:
                    owner.terminate()
                    # Allow ctrlc's signal thread to set cancellation while
                    # the SQLite write is still blocked.
                    select.select([connection.sock], [], [], 0.2)
            refused(connection, {409, 503})
            FILE.write_bytes(original)
            if mode == "edit" and owner.poll() is None:
                try:
                    with request(address, mode) as again:
                        refused(again, {409, 503})
                except ConnectionError:
                    pass
    assert cli("runs") == [] and not launches()
    with listener() as (_, address):
        with worker(gate, mode, post(address, mode, 202)) as run:
            assert [row["run_id"] for row in cli("runs")] == [run]
        finished(run)
    assert [row[0] for row in launches()] == [run]


def main():
    global WEAVE
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    WEAVE = parser.parse_args().weave.resolve(strict=True)
    with workspace() as gate:
        simultaneous(gate)
    with workspace() as gate:
        lost_reply(gate)
    for mode in ("edit", "stop", "fault"):
        with workspace() as gate:
            before_commit(gate, mode)
    print("PASS durable webhook admission, busy replay, owner loss, forget, edit and stop")


if __name__ == "__main__":
    main()
