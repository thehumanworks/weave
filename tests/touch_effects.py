"""A second tap on a replaced toolbar must not publish a draft or start a run."""

import argparse
import json
import os
from pathlib import Path
import tempfile
from time import monotonic, sleep

from acceptance import ROOT, Screen
from browser_ui import keys
from graphics import Graphics
from mcp_handoff import cli
from mcp_stdio import isolated_env
from triggers_ui import ESC, canvas


def middle(ui, label):
    x, y = ui.find(label, last=True)
    assert y == len(ui.screen.display) - 2, ui.text()
    return x + len(label) // 2, y


def twice(ui, point):
    ui.tap(point)
    ui.tap(point)


def edit(ui, path, case):
    original = path.read_bytes()
    if case == "back":
        ui.send(b"T")
        # The far right used to close this menu right above Run.
        # Activity now replaces that cell with a read-only refresh.
        _, y = middle(ui, "Back")
        middle(ui, "Activity")
        twice(ui, (ui.screen.columns - 1, y))
        assert "Activity · no runs" in ui.screen.display[0], ui.text()
        middle(ui, "Refresh")
        assert path.read_bytes() == original
        twice(ui, middle(ui, "Back"))
        canvas(ui)
        ui.send(b"T")
        assert "Triggers" in ui.screen.display[0], ui.text()
        twice(ui, middle(ui, "Back"))
    elif case == "place":
        keys(ui, "aij")
        label = "Place here" if "Place here" in ui.screen.display[-2] else "Place"
        twice(ui, middle(ui, label))
    else:
        # Same visible horizontal wire in text and in the Kitty bitmap.
        x, y = ui.find("received", last=True)
        ui.tap((x - 6, y + 1))
        twice(ui, middle(ui, "Delete wire"))
    canvas(ui)
    assert path.read_bytes() == original, ui.text()
    if case != "back":
        assert "*" in ui.screen.display[0], ui.text()
        ui.tap("Save", last=True)
        ui.find("Saved")
        saved = json.loads(path.read_bytes())
        if case == "place":
            assert len(saved["nodes"]) == 3 and saved["edges"]
        else:
            assert len(saved["nodes"]) == 2 and not saved["edges"]


def repeat_run(ui, runs):
    point = middle(ui, "Run")
    ui.tap(point)
    ui.wait_for("Run complete", timeout=8)
    completed = ui.screen.display[-2]
    ui.tap(point)
    assert "View" in completed, ui.text()
    ui.find("Node details")
    canvas(ui)
    first, = runs()
    assert first["status"] == "succeeded"
    # Inspect the first result and deliberately start another run.
    ui.send(b"\r")
    ui.find("Node details")
    ui.send(ESC)
    ui.tap("Run", last=True)
    ui.wait_for("Run complete", timeout=8)
    latest = runs()
    ids = {r["run_id"] for r in latest}
    assert len(latest) == len(ids) == 2 and first["run_id"] in ids
    assert all(r["status"] == "succeeded" for r in latest)


def repeat_stop(ui, root, runs, gate, held):
    calls = root / "calls"
    launch = middle(ui, "Run")
    ui.tap(launch)
    ui.wait_for("Stop", timeout=8)
    deadline = monotonic() + 8
    while not (calls.exists() and calls.stat().st_size):
        assert monotonic() < deadline, ui.text()
        sleep(0.01)
    if held:
        # While running, the former Run target should inspect the same run.
        assert "View" in ui.screen.display[-2], ui.text()
        ui.tap(launch)
        ui.wait_for("Node details", timeout=8)
        ui.send(ESC)
        ui.wait_for("Stop", timeout=8)
    x, y = ui.find("Stop", last=True)
    assert ("Canvas" if ui.screen.columns < 124 else "Flow") in ui.screen.display[0], ui.text()
    point = x + 2, y
    ui.pointer(*point)
    if held:
        # The worker finishes between the press and release on Stop.
        gate.write(b"done\n")
        ui.wait_for("Run complete", timeout=8)
        header = ui.screen.display[0]
    ui.pointer(*point, "up")
    if held:
        assert ui.screen.display[0] == header, ui.text()
    else:
        ui.wait_for("Run cancelled", timeout=8)
    header = ui.screen.display[0]
    ui.tap(point)
    restarted = "Stop" in ui.text()
    if restarted:
        ui.send(b"\x03")
        ui.wait_for("Run cancelled", timeout=8)
    canvas(ui)
    assert calls.read_bytes() == b"x" and not restarted, ui.text()
    assert [r["status"] for r in runs()] == ["succeeded" if held else "cancelled"]
    # On desktop the old Stop coordinates must not toggle Kitty off either.
    assert ui.screen.display[0] == header, ui.text()
    if isinstance(ui, Graphics) and ui.screen.columns == 124:
        assert ui.image is not None, ui.text()


def exercise(weave, root, screen, cols, rows, case):
    path = root / "report.json"
    report = json.loads((ROOT / "examples/triggers.json").read_bytes())
    assert [n["task"]["kind"] for n in report["nodes"]] == ["json_input", "json_output"]
    assert "path" not in report["nodes"][1]["task"]
    del report["triggers"]  # The empty Triggers menu fits even at 22×9.
    tools = root / "bin"
    tools.mkdir()
    if case in ("stop", "held"):
        # Signal readiness only once the shell can receive the release.
        # No external tools, providers or network.
        os.mkfifo(root / "gate")
        report = {"version": 1, "nodes": [{"id": "idle", "task": {
            "kind": "shell", "command": "exec 3<gate; printf x >> calls; read line <&3",
        }}], "edges": []}
    path.write_text(json.dumps(report))
    env = {**isolated_env(root), "PATH": str(tools), "TERM": "xterm-256color"}
    flags = ["--text"] if screen is Screen else []
    if cols < 124:
        flags.append("--mobile")

    def runs():
        return cli(weave, root, env, "runs", "--json", structured=True)

    with screen([weave, "edit", *flags, path], root, env, cols, rows) as ui:
        if case in ("stop", "held"):
            with (root / "gate").open("r+b", buffering=0) as gate:
                repeat_stop(ui, root, runs, gate, case == "held")
        elif case == "run":
            repeat_run(ui, runs)
        else:
            edit(ui, path, case)
    if case not in ("run", "stop", "held"):
        assert not (root / "state/weave.sqlite3").exists(), case


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve(strict=True)
    for screen in (Screen, Graphics):
        for cols, rows in ((22, 9), (38, 20), (124, 35)):
            cases = ["back", "place", "run", "stop", "held"]
            if cols == 124:
                cases.append("wire")
            for case in cases:
                with tempfile.TemporaryDirectory(prefix="weave-touch-") as folder:
                    exercise(weave, Path(folder).resolve(), screen, cols, rows, case)
            print(f"PASS {screen.__name__} {cols}×{rows} repeated taps preserve intent")
