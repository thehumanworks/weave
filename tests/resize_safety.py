"""Changing the viewport or a form value cannot turn an old tap into consent."""

import argparse
import json
from pathlib import Path
import tempfile

from acceptance import ROOT, Screen
from browser_ui import keys
from graphics import Graphics
from mcp_handoff import cli
from mcp_stdio import isolated_env
from triggers_ui import canvas, replace

REPORT = (ROOT / "examples/triggers.json").read_bytes()
COUNTER = json.dumps({"version": 1, "nodes": [{"id": "bad", "task": {
    "kind": "shell", "command": "printf x >> calls; exit 1",
}}], "edges": []}).encode()


def shrink(ui, request):
    # Opening the soft keyboard moves Apply/Delete over the previous menu row.
    x, y = ui.find(request)
    cols = ui.screen.columns
    point = (max(x + 3, cols // 4 + 1), y)
    assert cols // 4 <= point[0] < cols // 2 and y >= 7
    ui.tap(point)
    assert ("Apply" if request == "Fresh run" else "Delete") in ui.screen.display[-2]
    ui.resize(cols, y + 2)
    ui.frame()
    ui.tap(point)
    ui.find("Size changed")
    keys(ui, "ysd\r")
    ui.find("Size changed")

    # Resizing while holding Review invalidates even this harmless press.
    held = ui.find("Review")
    ui.pointer(*held)
    ui.resize(cols + 1, y + 2)
    ui.frame()
    ui.pointer(*held, "up")
    ui.find("Size changed")
    ui.resize(cols, y + 2)
    ui.frame()


def fresh(ui, root, runs):
    calls = root / "calls"
    ui.send(b"r")
    ui.wait_for("bad failed", timeout=8)
    first, = runs()
    assert first["status"] == "failed"
    keys(ui, "u\r")
    shrink(ui, "Fresh run")
    point = ui.find("Review")
    # This exact cell was held across two resizes. It must stay inert
    # even on the original layout. Review from another cell on the label.
    ui.tap(point)
    ui.find("Size changed")
    ui.find("tap nearby")
    point = (point[0] + 1, point[1])
    ui.tap(point)
    ui.tap(point)
    ui.find("Apply", last=True)
    assert calls.read_bytes() == b"x" and runs() == [first], ui.text()
    ui.tap("Apply", last=True)
    ui.wait_for("bad failed", timeout=8)
    after = runs()
    assert len(after) == 2 and first in after
    assert len({r["run_id"] for r in after}) == 2
    assert all(r["status"] == "failed" for r in after)
    assert calls.read_bytes() == b"xx"


def delete(ui, path):
    keys(ui, " b")  # Toggle the failure policy without saving.
    assert "*" in ui.screen.display[0]
    ui.send(b"b")
    shrink(ui, "Delete")
    assert path.read_bytes() == REPORT
    # Another writer published while the operator was reading the question.
    path.write_bytes(REPORT + b"\n")
    ui.send(b"a")
    ui.find("Delete", last=True)
    ui.tap("Delete", last=True)
    ui.find("File changed")
    canvas(ui)
    assert "*" in ui.screen.display[0]
    ui.send(b"z")
    assert "*" not in ui.screen.display[0]
    assert path.read_bytes() == REPORT + b"\n"


def paste(ui, root):
    keys(ui, " b c")  # A dirty draft and Save a copy.
    replace(ui, "first")
    point = ui.find("Apply", last=True)
    ui.pointer(*point)
    ui.send(b"\x1b[200~.other\x1b[201~")
    ui.pointer(*point, "up")
    assert not (root / "first").exists() and not (root / "first.other").exists()
    ui.find("first.other")
    ui.tap("Apply", last=True)
    assert json.loads((root / "first.other").read_bytes()) == {
        **json.loads(REPORT), "on_failure": "rollback",
    }


def exercise(weave, root, screen, cols, rows, case):
    path = root / "report.json"
    path.write_bytes(COUNTER if case == fresh else REPORT)
    (root / "bin").mkdir()
    env = {**isolated_env(root), "TERM": "xterm-256color", "PATH": str(root / "bin")}
    args = [weave, "edit"]
    if screen is Screen:
        args.append("--text")
    if cols < 124:
        args.append("--mobile")
    # The delete and run menu rows need some headroom before shrinking.
    if case != paste:
        rows = max(rows, 20)
    with screen([*args, path], root, env, cols, rows) as ui:
        if case == fresh:
            fresh(ui, root, lambda: cli(weave, root, env, "runs", "--json", structured=True))
        elif case == delete:
            delete(ui, path)
        else:
            paste(ui, root)
    if case != fresh:
        assert not (root / "state/weave.sqlite3").exists()
    if case != delete:
        assert path.read_bytes() == (COUNTER if case == fresh else REPORT)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve(strict=True)
    for screen in (Screen, Graphics):
        for cols, rows in ((22, 9), (38, 20), (124, 35)):
            for case in (fresh, delete, paste):
                with tempfile.TemporaryDirectory(prefix="weave-resize-") as tmp:
                    exercise(weave, Path(tmp).resolve(), screen, cols, rows, case)
            print(f"PASS {screen.__name__} {cols} columns resize and paste consent")
