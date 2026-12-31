"""Inspect a large local interruption without changing the run or its locks.

Six valid shell outputs exceed the scoped MCP inspection limit once the
journal escapes their NULs. The local editor must still reach recovery.
"""

import argparse
import json
import os
import shlex
import signal
import sqlite3
import sys
from contextlib import closing
from pathlib import Path
from time import monotonic

import trigger_receipts as h
from acceptance import Screen
from trigger_activity_ui import KEY, activity, editor
from triggers_ui import canvas


TASK = """
import os, socket, sys
sys.stdin.buffer.read()
step = os.environ["WEAVE_STEP_ID"]
with open("steps", "a") as log:
    print(step, file=log)
if step == "wait":
    with socket.socket(socket.AF_UNIX) as gate:
        gate.settimeout(10)
        gate.connect("gate")
        gate.recv(1)
else:
    sys.stdout.buffer.write(bytes(950_000))
"""


def interrupt(gate):
    graph = json.loads(h.FILE.read_bytes())
    graph["nodes"] = graph["nodes"][:1]
    graph["edges"] = []
    command = "exec " + shlex.join([sys.executable, "-IBc", TASK])
    previous = "event"
    steps = [f"data{i}" for i in range(6)] + ["wait"]
    for step in steps:
        kind = "json" if previous == "event" else "text"
        graph["nodes"].append({"id": step, "task": {
            "kind": "shell", "command": command, "inputs": {"in": kind},
        }})
        graph["edges"].append({"from": previous + ".out", "to": step + ".in"})
        previous = step
    h.FILE.write_text(json.dumps(graph))

    with h.listener() as (owner, address):
        run = h.post(address, KEY, 202)
        gate.settimeout(20)
        with gate.accept()[0] as child:
            child.settimeout(5)
            owner.kill()
            assert owner.wait(timeout=5) == -signal.SIGKILL
            child.sendall(b"+")
            assert child.recv(1) == b""
    assert Path("steps").read_text().splitlines() == steps
    with closing(sqlite3.connect(h.DB)) as db:
        size, = db.execute(
            "SELECT sum(length(CAST(record AS BLOB))) FROM events "
            "WHERE run_id=? AND step LIKE 'data%' AND json_extract(record, '$.status')='succeeded'",
            (run,),
        ).fetchone()
        assert size > 32 * 1024 * 1024, size
    return run


def check(gate):
    run = interrupt(gate)
    launches = Path("steps").read_bytes()
    before = h.cli("triggers", h.FILE, "--activity")["activity"]
    assert before["blocker"]["run_id"] == run and before["blocker"]["status"] == "interrupted"
    lock = h.DB.parent / f"{run}.lock"
    backup = lock.with_suffix(".bak")
    with editor(Screen, 22, 9) as ui:
        activity(ui, blocked="inbox")
        # Simulate an incomplete restore after the row was displayed.
        lock.rename(backup)
        ui.send(b"\r")
        assert not lock.exists()
        assert any(hint in ui.text().lower() for hint in ("unavailable", "refresh")), ui.text()
        assert "Inspect results" not in ui.text() and "Resolve unknown" not in ui.text()
        backup.rename(lock)
        canvas(ui)
        activity(ui, blocked="inbox")
        os.write(ui.master, b"\r")
        ui.frame(monotonic() + 20)
        ui.find("Resolve unknown")
        canvas(ui)
    assert Path("steps").read_bytes() == launches
    assert h.cli("triggers", h.FILE, "--activity")["activity"] == before


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    h.WEAVE = parser.parse_args().weave.resolve(strict=True)
    with h.workspace() as gate:
        check(gate)
    print("PASS large interrupted delivery and missing owner lock")
