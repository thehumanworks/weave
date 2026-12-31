"""A repeated tap across resize must not publish or launch a pending edit."""

import argparse
import json
from pathlib import Path
import tempfile

from acceptance import Screen
from browser_ui import keys
from graphics import Graphics
from mcp_handoff import cli
from mcp_stdio import isolated_env
from triggers_ui import replace


def snapshot(root):
    # Include the editor's recent-file index. No new journal or child marker.
    return {p.relative_to(root): (p.stat().st_ino, p.read_bytes())
            for p in root.rglob("*") if p.is_file()}


def exercise(weave, root, screen, case, width, narrow, rows, x):
    path = root / "tiny.json"
    calls = root / "calls"
    task = {"kind": "shell", "command": "printf old"}
    graph = {"version": 1, "nodes": [
        {"id": "step", "task": task, "position": {"x": 7, "y": 2}},
    ], "edges": []}
    path.write_text(json.dumps(graph))
    command = "printf x >>calls"
    env = {**isolated_env(root), "TERM": "xterm-256color", "PATH": str(root / "empty")}
    flags = ["--text"] if screen is Screen else []
    if width < 124:
        flags.append("--mobile")

    with screen([weave, "edit", *flags, path], root, env, width, rows) as ui:
        keys(ui, "ee")
        replace(ui, command)
        before = snapshot(root)
        assert not calls.exists() and not (root / "state/weave.sqlite3").exists()
        y = rows - 2
        start = (x, y)
        end = (x + int(case == "endpoints"), y)
        apply = ui.find("Apply", last=True)
        assert apply[1] == y and apply[0] <= x <= end[0] < apply[0] + 5
        ui.pointer(*start)
        if case == "restore":
            # The press itself spanned an unusable layout. Even a return
            # to the original geometry cannot complete the old press.
            ui.resize(20, 7)
            ui.wait_for("Resize", timeout=5)
            ui.send(b"q")  # Ignored in a hidden field. No new target yet.
            ui.find("Resize")
            ui.resize(width, rows)
            ui.wait_for("Apply", timeout=5)
            ui.pointer(*end, "up")
            ui.tap(start)
            ui.find("Apply", last=True)
            assert snapshot(root) == before
            # A real paste releases the old target and edits the same input.
            suffix = " # 雪"
            ui.send(b"\x1b[200~" + suffix.encode() + b"\x1b[201~")
            command += suffix
            ui.tap(start)
        else:
            ui.pointer(*end, "up")
        ui.wait_for("Menu", timeout=5)
        assert "*" in ui.screen.display[0] and snapshot(root) == before

        if case == "held":
            ui.pointer(*start)
        ui.resize(narrow, rows)
        ui.frame()
        if case == "save":
            ui.resize(width, rows)
            ui.frame()
            ui.resize(narrow, rows)
            ui.frame()
        if case == "held":
            ui.pointer(*start, "up")
        # Confirm the actual overlap, including the right-hand desktop
        # padding. Both endpoints may be distinct cells on a single button.
        label = "Save" if case == "save" else "Run"
        left, row = ui.find(label, last=True)
        assert row == y and left <= x <= left + len(label) + 1, ui.text()
        for point in (start, end, start):
            ui.tap(point)
            assert ui.proc.poll() is None and "*" in ui.screen.display[0], ui.text()
            assert "Run" in ui.screen.display[-2] and "Save" in ui.screen.display[-2], ui.text()
            assert snapshot(root) == before, ui.text()

        if case == "save":
            ui.tap((x + 1, y))
            ui.wait_for("Saved", timeout=5)
            assert not calls.exists() and not (root / "state/weave.sqlite3").exists()
            ui.send(b"r")
        elif case == "held":
            # A fresh, deliberate tap on the original desktop Run padding.
            ui.tap((x - 1, y))
        elif case == "endpoints":
            ui.send(b"v")
            ui.wait_for("Valid", timeout=5)
            ui.tap(start)
        else:
            ui.tap((x + 1, y))
        ui.wait_for("Run complete", timeout=8)
        if case != "save":
            assert path.read_bytes() == before[path.relative_to(root)][1]
            ui.send(b"s")
            ui.wait_for("Saved", timeout=5)
        task["command"] = command
        assert path.read_bytes() == (json.dumps(graph, ensure_ascii=False, indent=2) + "\n").encode()

    run, = cli(weave, root, env, "runs", "--json", structured=True)
    assert run["source"] == str(path) and run["status"] == "succeeded"
    assert calls.read_bytes() == b"x"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    binary = parser.parse_args().weave.resolve(strict=True)
    for renderer in (Screen, Graphics):
        for scenario in (
            ("run", 48, 22, 20, 18),
            ("save", 80, 38, 20, 29),
            ("held", 124, 48, 35, 46),
            ("endpoints", 48, 22, 9, 18),
            ("restore", 48, 22, 20, 18),
        ):
            with tempfile.TemporaryDirectory(prefix="weave-reflow-") as folder:
                exercise(binary, Path(folder).resolve(), renderer, *scenario)
        print(f"PASS {renderer.__name__} repeated Apply after layout changes")
