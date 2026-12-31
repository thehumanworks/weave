"""Backing out of Input variables must neither cancel nor apply a command."""

import argparse
import json
import os
from pathlib import Path
import tempfile
from time import monotonic, sleep

from browser_ui import keys
from inspect_inputs import Clipboard, Kitty
from mcp_handoff import cli
from mcp_stdio import isolated_env
from triggers_ui import ESC, replace


def exercise(binary, root, screen, cols, rows, paged):
    # With a second page, the old Back target covered the command's Cancel
    # and the left edge of Apply. A single-page Back also covered Cancel.
    count = (rows - 5) // 2 + 1 if paged else 1
    ports = [f"p{i:02}" for i in range(count)]
    command = "printf original" if paged else "exec 3<gate; printf x >> calls; read line <&3"
    task = {"kind": "shell", "command": command, "inputs": dict.fromkeys(ports, "text")}
    graph = {
        "version": 1,
        "nodes": [
            {"id": "combine", "task": task, "position": {"x": 30, "y": 2}},
            *({"id": name, "task": {"kind": "text_input", "value": "sample"},
               "position": {"x": 1, "y": i * 6}} for i, name in enumerate(ports)),
        ],
        "edges": [{"from": f"{name}.out", "to": f"combine.{name}"} for name in ports],
    }
    path = root / "vars.json"
    path.write_text(json.dumps(graph))
    original = path.stat().st_ino, path.read_bytes()
    calls = root / "calls"
    os.mkfifo(root / "gate")
    (root / "bin").mkdir()
    env = {**isolated_env(root), "PATH": str(root / "bin"), "TERM": "xterm-256color",
           "SSH_TTY": "/dev/test"}
    flags = ["--text"] if screen is Clipboard else []
    if cols < 124:
        flags.append("--mobile")
    with (root / "gate").open("r+b", buffering=0), screen(
        [binary, "edit", *flags, path], root, env, cols, rows
    ) as ui:
        if not paged:
            ui.send(b"r")
            ui.wait_for("Stop", timeout=5)
            end = monotonic() + 5
            while not (calls.exists() and calls.stat().st_size):
                assert monotonic() < end, ui.text()
                sleep(0.01)
        keys(ui, "ee")
        ui.wait_for("Vars", timeout=5)
        replace(ui, "printf '雪a界'")
        for _ in range(2):
            ui.send(b"\x1b[D")
        ui.tap("Vars", last=True)
        ui.wait_for("Input variables", timeout=5)
        ui.find("p00.out")
        if paged:
            ui.tap("Next", last=True)
            ui.find(f"{ports[-1]}.out")
            ui.tap("Prev", last=True)
            ui.find("p00.out")
        x, y = ui.find("Back")
        here = (x + 2, y)
        ui.tap(here)
        ui.find("雪a界")
        ui.tap(here)
        ui.find("雪a界")
        ui.find("Apply", last=True)
        assert y == 0 and ui.copied is None, ui.text()
        if not paged:
            ui.find("Stop")
        # Both header rows must be safe, including the right edge.
        ui.send(b"\t")
        ui.find("Input variables")
        ui.tap((5, 1))
        ui.tap((5, 1))
        ui.find("雪a界")
        assert ui.copied is None
        if not paged:
            ui.find("Stop")
        ui.send(b"\t")
        ui.find("Input variables")
        ui.resize(cols, 7)
        ui.wait_for("Resize", timeout=5)
        ui.send(b"q")
        ui.send(b"\x03")
        ui.resize(cols, rows)
        ui.wait_for("Input variables", timeout=5)
        ui.send(b"\x03")
        ui.send(ESC)
        ui.wait_for(lambda _: "Apply" in ui.screen.display[-2] and
                    "Stop" not in ui.screen.display[0], timeout=8)
        ui.find("雪a界")
        ui.send(b"!")
        ui.tap("Apply", last=True)
        ui.find("Menu", last=True)
        assert (path.stat().st_ino, path.read_bytes()) == original
        assert ui.copied is None
        ui.send(b"s")
        ui.wait_for("Saved", timeout=5)
    task["command"] = "printf '雪a!界'"
    assert path.read_bytes() == (json.dumps(graph, ensure_ascii=False, indent=2) + "\n").encode()
    if paged:
        assert not calls.exists() and not (root / "state/weave.sqlite3").exists()
    else:
        run, = cli(binary, root, env, "runs", "--json", structured=True)
        assert run["status"] == "cancelled" and calls.read_bytes() == b"x"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve(strict=True)
    for renderer in (Clipboard, Kitty):
        for width, height in ((22, 9), (38, 20), (124, 35)):
            for pages in (False, True):
                with tempfile.TemporaryDirectory(prefix="weave-vars-") as tmp:
                    exercise(weave, Path(tmp).resolve(), renderer, width, height, pages)
            print(f"PASS {renderer.__name__} {width}×{height} variable picker preserves edits")
