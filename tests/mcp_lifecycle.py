"""Stop a live MCP call over real pipes, then verify its child and saved run."""

import argparse
import fcntl
import json
import os
import shlex
import signal
import socket
import sqlite3
import sys
import tempfile
from contextlib import closing, contextmanager
from pathlib import Path
from time import monotonic, sleep

from mcp_edit import PHONE, call, check_result, cli, worksheet
from mcp_operations import cli as journal_cli
from mcp_stdio import StdioClient

# Only this process holds the connected end. EOF proves it has stopped work.
# Test failure closes the gate, and even a lost harness cannot strand a worker.
CHILD = """
import os, socket, sys
from pathlib import Path
run = os.environ['WEAVE_RUN_ID']
with open('launches', 'a') as log:
    print(run, file=log)
print('private-stdout', flush=True)
print('private-stderr', file=sys.stderr, flush=True)
with socket.socket(socket.AF_UNIX) as conn:
    conn.settimeout(12)
    conn.connect('gate')
    if conn.recv(1) == b'+':
        Path('effect').write_text(run)
"""


@contextmanager
def workspace():
    with tempfile.TemporaryDirectory(prefix="weave-life-") as folder, socket.socket(socket.AF_UNIX) as gate:
        cwd = Path(folder).resolve()
        # Darwin limits the full address to 104 bytes, including TMPDIR.
        original = Path.cwd()
        try:
            os.chdir(cwd)
            gate.bind("gate")
        finally:
            os.chdir(original)
        gate.listen()
        gate.settimeout(3)
        command = "exec " + shlex.join([sys.executable, "-IBc", CHILD, "private-command"])
        task = {"kind": "shell", "command": command}
        (cwd / PHONE).write_text(json.dumps({
            "version": 1, "nodes": [{"id": "slow", "task": task}], "edges": [],
        }))
        yield cwd, gate


def server(weave, cwd, timeout=5):
    args = ("--file", PHONE, "--history", "--allow-run", "--timeout", str(timeout))
    return StdioClient(weave, cwd, args=args)


@contextmanager
def hold_commit(cwd):
    # Block the final journal commit after the child has reported ready. This
    # exposes the drain window deterministically, even on a fast machine.
    with closing(sqlite3.connect(cwd / "state/weave.sqlite3")) as db:
        db.execute("BEGIN IMMEDIATE")
        yield


def approved(weave, cwd, client):
    base = worksheet(client)["base"]
    preview = call(client, "weave_preview_run", {"base": base})
    cli(weave, cwd, "approve", preview["proposal"], "--yes")
    return {"proposal": preview["proposal"]}


def progress(client, token, expected, previous=-1):
    message = client.receive()
    assert message.get("method") == "notifications/progress" and "id" not in message, message
    assert "private-" not in json.dumps(message), message
    params = message["params"]
    assert params["progressToken"] == token and params["progress"] > previous, params
    assert expected in params["message"].lower(), params
    return params["progress"]


@contextmanager
def running(client, gate, args, token=None):
    params = {"name": "weave_execute", "arguments": args}
    if token is not None:
        params["_meta"] = {"progressToken": token}
    request = client.send_request("tools/call", params)
    child, _ = gate.accept()
    with child:
        child.settimeout(3)
        run = (client.cwd / "launches").read_text().splitlines()[-1]
        step = None
        if token is not None:
            # Drain both pre-stop messages. A later update here would be new,
            # not a delayed notification queued before cancellation.
            started = progress(client, token, run)
            step = progress(client, token, "running", started)
        yield request, run, child, step


def result(client, request, **options):
    message = client.receive()
    assert message.get("id") == request and "private-" not in json.dumps(message), message
    return check_result(message["result"], **options)


def wait_for_drain(client, run):
    # A cancelled request has no completion reply to synchronize on.
    deadline = monotonic() + 3
    while True:
        view = client.call_tool("weave_run", {"run_id": run})
        if not view.get("isError"):
            return check_result(view)
        check_result(view, error=True, code="busy")
        assert monotonic() < deadline, "server did not drain"
        sleep(0.01)


def inspect(weave, cwd, client, run, status):
    view = wait_for_drain(client, run)
    saved = json.loads(cli(weave, cwd, "show", run, "--json"))
    assert view["status"] == saved["status"] == status, (view, saved)
    assert view["run_id"] == saved["run_id"] == run and view["revision"] == saved["revision"]
    step = "unknown" if status == "interrupted" else status
    assert view["steps"][0]["status"] == saved["nodes"]["slow"]["status"] == step, view
    return view


def cancel(client, request):
    # Keep the independent client's normal response filtering disabled so a
    # leaked completion for the cancelled ID fails the next protocol check.
    client.notify("notifications/cancelled", {"requestId": request})


def cancel_and_continue(weave):
    with workspace() as (cwd, gate), server(weave, cwd) as client:
        client.discover()
        first = approved(weave, cwd, client)
        second = approved(weave, cwd, client)
        with running(client, gate, first, "stop") as (old, run, child, _):
            call(client, "weave_execute", second, error=True, code="busy")
            with hold_commit(cwd):
                cancel(client, old)
                assert child.recv(1) == b""
                call(client, "weave_execute", second, error=True, code="busy")
        stopped = inspect(weave, cwd, client, run, "cancelled")
        assert stopped["can_retry"] and not (cwd / "effect").exists(), stopped
        call(client, "weave_execute", first, error=True, code="proposal_unavailable")

        # The busy probes did not consume the second approval. Neither a late
        # cancellation nor a string resembling this numeric ID can stop it.
        with running(client, gate, second, 17) as (current, next_run, child, step):
            cancel(client, old)
            cancel(client, str(current))
            for malformed in ({"reason": 1}, {"_meta": "bad"}):
                client.notify("notifications/cancelled", {"requestId": current, **malformed})
            call(client, "weave_execute", first, error=True, code="busy")
            child.sendall(b"+")
            assert child.recv(1) == b""
            progress(client, 17, "succeeded", step)
            completed = result(client, current)
        assert completed == inspect(weave, cwd, client, next_run, "succeeded")
        assert (cwd / "launches").read_text().splitlines() == [run, next_run]
        assert run != next_run and (cwd / "effect").read_text() == next_run


def deadline(weave, override):
    with workspace() as (cwd, gate), server(weave, cwd, timeout=1) as client:
        client.discover()
        args = approved(weave, cwd, client)
        with running(client, gate, args, "deadline") as (request, run, child, _):
            with hold_commit(cwd):
                assert child.recv(1) == b""
                if override:
                    cancel(client, request)
                call(client, "weave_execute", args, error=True, code="busy")
            if not override:
                result(client, request, error=True, code="timed_out")
        inspect(weave, cwd, client, run, "cancelled")
        assert not (cwd / "effect").exists()


def backpressure(weave):
    # Delay the client's reading until *after* a cancellation has stopped
    # the child. A blocking writer would strand it behind the tool schemas.
    with workspace() as (cwd, gate), server(weave, cwd) as client:
        client.initialize()
        args = approved(weave, cwd, client)
        with running(client, gate, args) as (request, run, child, _):
            requests = [client.send_request("tools/list") for _ in range(32)]
            cancel(client, request)
            assert child.recv(1) == b""
            size = 0
            for ident in requests:
                frame = client.receive()
                assert frame.get("id") == ident and frame["result"]["tools"], frame
                size += len(json.dumps(frame))
            assert size > 128 * 1024
        inspect(weave, cwd, client, run, "cancelled")
        assert not (cwd / "effect").exists()


@contextmanager
def disconnecting(client):
    # A deliberate SIGKILL or output disconnect precludes normal EOF checks.
    client.__enter__()
    try:
        yield client
    finally:
        client.__exit__(ConnectionAbortedError)


def disconnect(weave, mode):
    with workspace() as (cwd, gate):
        server_client = server(weave, cwd)
        abrupt = mode in ("pipe", "write", "kill")
        with (disconnecting(server_client) if abrupt else server_client) as client:
            client.discover()
            args = approved(weave, cwd, client)
            owner = client.process
            with running(client, gate, args) as (_, run, child, _):
                if mode == "kill":
                    owner.kill()
                    assert owner.wait(timeout=3) == -signal.SIGKILL
                    child.sendall(b"+")  # an orphan effect after owner death
                    assert child.recv(1) == b""
                else:
                    with hold_commit(cwd):
                        if mode == "eof":
                            owner.stdin.close()
                        elif mode == "term":
                            owner.terminate()
                        else:
                            owner.stdout.close()
                            if mode == "write":
                                client.send_request("tools/list")  # force a write
                        assert child.recv(1) == b""
                        assert owner.poll() is None, "server exited before drain"
                    status = owner.wait(timeout=3)
                    assert status == 0 or (abrupt and status > 0), status
        with server(weave, cwd) as reopened:
            reopened.discover()
            call(reopened, "weave_execute", args, error=True, code="proposal_unavailable")
            if mode == "kill":
                assert (cwd / "effect").read_text() == run
                view = inspect(weave, cwd, reopened, run, "interrupted")
                assert not view["can_retry"], view
                call(reopened, "weave_preview_recovery", {
                    "run_id": run, "revision": view["revision"], "action": "retry",
                }, error=True, code="unknown_effects")
                assert "resolve" in cli(weave, cwd, "retry", run, "--dry-run", success=False)
            else:
                assert not (cwd / "effect").exists()
                inspect(weave, cwd, reopened, run, "cancelled")
            assert (cwd / "launches").read_text().splitlines() == [run]


def wait_for_owner(lock):
    # A writer takes the run's exclusive lock before the first SQLite write.
    deadline = monotonic() + 3
    with lock.open("rb") as probe:
        while True:
            try:
                fcntl.flock(probe, fcntl.LOCK_SH | fcntl.LOCK_NB)
            except BlockingIOError:
                return
            fcntl.flock(probe, fcntl.LOCK_UN)
            assert monotonic() < deadline, "request never acquired run ownership"
            sleep(0.005)


def cancel_before_admission(weave, action):
    with workspace() as (cwd, _), server(weave, cwd) as client:
        state = cwd / "state"
        task = {"kind": "shell", "command": "printf ready", "compensate": "cat > undo"}
        fail = {"kind": "shell", "command": "cat >> launched; exit 1", "inputs": {"in": "text"}}
        (cwd / PHONE).write_text(json.dumps({
            "version": 1, "nodes": [{"id": "seed", "task": task}, {"id": "job", "task": fail}],
            "edges": [{"from": "seed.out", "to": "job.in"}],
        }))
        saved = journal_cli(weave, cwd, state, "run", PHONE, "--json", code=1, structured=True)
        run = saved["run_id"]
        client.discover()
        before = call(client, "weave_run", {"run_id": run})
        assert before["can_retry"] and before["can_rollback"]
        if action in ("start", "edit"):
            args = approved(weave, cwd, client)
        else:
            preview = call(client, "weave_preview_recovery", {
                "run_id": run, "revision": saved["revision"], "action": action,
            })
            args = {"proposal": preview["proposal"]}
            cli(weave, cwd, "approve", args["proposal"], "--yes")
        with hold_commit(cwd):
            request = client.send_request("tools/call", {"name": "weave_execute", "arguments": args})
            if action in ("start", "edit"):
                deadline = monotonic() + 3
                while len(new := list(state.glob("*.lock"))) < 2:
                    assert monotonic() < deadline, "new run did not reach admission"
                    sleep(0.005)
                wait_for_owner(next(p for p in new if p.stem != run))
            else:
                wait_for_owner(state / f"{run}.lock")
            if action == "edit":
                with (cwd / PHONE).open("a") as document:
                    document.write("\n")
            else:
                cancel(client, request)
                # Synchronize cancellation before releasing SQLite's writer.
                client.request("server/discover")
        if action == "edit":
            result(client, request, error=True, code="execution_stopped")
        after = wait_for_drain(client, run)
        assert before == after, (action, before["revision"], after["revision"], after["status"])
        listing = call(client, "weave_runs")["runs"]
        assert len(listing) == 1 and listing[0]["revision"] == before["revision"], listing
        assert not (cwd / "undo").exists() and (cwd / "launched").read_text() == "ready"
        call(client, "weave_execute", args, error=True, code="proposal_unavailable")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve()
    cancel_and_continue(weave)
    backpressure(weave)
    for override in (False, True):
        deadline(weave, override)
    for mode in ("eof", "term", "write", "pipe", "kill"):
        disconnect(weave, mode)
    for action in ("rollback", "retry", "start", "edit"):
        cancel_before_admission(weave, action)
    print("PASS MCP progress, cancellation, drain, deadline, disconnect and owner loss")


if __name__ == "__main__":
    main()
