"""Find the run blocking another trigger without scanning unrelated samples.

A peer can repair that run and admit a new one while a phone still shows
the old row. Neither Enter nor releasing a finger may open its replacement.
"""

import argparse
import json
import signal
from contextlib import ExitStack
from pathlib import Path

import trigger_receipts as hooks
from acceptance import Screen
from graphics import Graphics
from triggers_ui import canvas

SIZES = ((22, 9), (38, 20), (124, 35))
KEY = "private-activity-key"


def editor(screen, cols, rows):
    args = [hooks.WEAVE, "edit"]
    if screen is Screen:
        args.append("--text")
    if cols < 124:
        args.append("--mobile")
    env = {**hooks.env(), "TERM": "xterm-256color", "SSH_TTY": "/dev/test"}
    return screen([*args, hooks.FILE], Path.cwd(), env, cols, rows)


def activity(ui, *, touch=False, blocked=None):
    if touch:
        ui.tap("Menu", last=True)
        ui.tap("Triggers")
        ui.tap("Activity", last=True)
    else:
        ui.send(b"A")
    assert "Activity" in ui.screen.display[0], ui.text()
    if isinstance(ui, Graphics):
        assert ui.image is None
    hooks.private(ui.text().encode())
    assert KEY not in ui.text() and "private receipt" not in ui.text()
    if blocked is None:
        assert "Blocked" not in ui.text(), ui.text()
        return
    row = ui.screen.display[2]
    assert "Blocked" in row and blocked in row, ui.text()
    return row.index(blocked), 3  # Lower half of the two-row target.


def interrupted(gate, trigger):
    with hooks.listener(trigger) as (owner, address):
        with hooks.worker(gate, KEY, hooks.post(address, KEY, 202), trigger) as run:
            owner.kill()
            assert owner.wait(timeout=5) == -signal.SIGKILL
    saved = hooks.cli("show", run)
    assert saved["status"] == "interrupted" and saved["nodes"]["work"]["status"] == "unknown"
    return saved


def samples(source):
    # Use the same source name and a harmless manual snapshot without a worker.
    graph = json.loads(source)
    graph["nodes"].pop()
    graph["edges"].clear()
    hooks.FILE.write_text(json.dumps(graph))
    for _ in range(16):
        assert hooks.cli("run", hooks.FILE)["status"] == "succeeded"
    hooks.FILE.write_bytes(source)


def check(gate):
    source = hooks.FILE.read_bytes()
    for screen in (Screen, Graphics):
        for cols, rows in SIZES:
            with editor(screen, cols, rows) as ui:
                activity(ui)
                canvas(ui)
                activity(ui, touch=True)
                canvas(ui, touch=True)
            assert not hooks.DB.exists()

    samples(source)
    old = interrupted(gate, "inbox")
    samples(source)
    with hooks.listener("audit") as (_, address):
        hooks.post(address, KEY, 429)
    runs = hooks.cli("runs", hooks.FILE)
    assert len(runs) == 33 and runs[16]["run_id"] == old["run_id"]
    with ExitStack() as stack:
        pending = []
        for screen in (Screen, Graphics):
            for cols, rows in SIZES:
                ui = stack.enter_context(editor(screen, cols, rows))
                activity(ui, blocked="inbox")
                ui.send(b"\r")
                ui.find("Resolve unknown")
                canvas(ui)
                point = activity(ui, touch=True, blocked="inbox")
                ui.tap(point)
                ui.find("Resolve unknown")
                ui.tap(point)
                ui.find("Resolve unknown")
                hooks.private(ui.text().encode())
                canvas(ui, touch=True)
                point = activity(ui, blocked="inbox")
                if screen is Graphics:
                    ui.pointer(*point)
                pending.append((ui, point))
                print(f"PASS {screen.__name__} {cols}×{rows} blocker in 2 keys and 4 taps")

        assert hooks.cli("show", old["run_id"]) == old
        assert len(hooks.launches()) == 1
        repaired = hooks.cli("resolve", old["run_id"], "work", "--revision",
                            str(old["revision"]), "--output", "effect")
        assert repaired["status"] == "succeeded"
        new = interrupted(gate, "audit")
        for ui, point in pending:
            if isinstance(ui, Graphics):
                ui.pointer(*point, "up")
            else:
                ui.send(b"\r")
            assert any(word in ui.text().lower() for word in ("changed", "stale", "refresh")), ui.text()
            assert "Inspect results" not in ui.text() and "Resolve unknown" not in ui.text(), ui.text()
            canvas(ui)
            activity(ui, blocked="audit")
            canvas(ui)
    assert hooks.cli("show", new["run_id"]) == new
    assert hooks.cli("show", old["run_id"]) == repaired
    assert [run for run, _ in hooks.launches()] == [old["run_id"], new["run_id"]]
    assert hooks.FILE.read_bytes() == source
    print("PASS fresh Activity without a journal and stale selection across peer repair")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    hooks.WEAVE = parser.parse_args().weave.resolve(strict=True)
    with hooks.workspace() as gate:
        check(gate)
