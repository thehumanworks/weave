"""Exercise canvas gestures on phone and desktop PTYs in text and Kitty modes."""

import argparse
import json
import sys
import tempfile
from pathlib import Path

from acceptance import ROOT, Screen
from graphics import Graphics


def exercise(binary, root, screen, cols, rows):
    # The third node is offscreen even on desktop. Its position and name put
    # it first in spatial and alphabetical order, but last in file order.
    graph = {
        "version": 1,
        "nodes": [
            {
                "id": "origin",
                "task": {"kind": "shell", "command": "true"},
                "position": {"x": 0, "y": 0},
            },
            {
                "id": "sink",
                "task": {
                    "kind": "shell",
                    "command": "cat",
                    "inputs": {"first": "text", "second": "text"},
                },
                "position": {"x": 0, "y": 7},
            },
            {
                "id": "away",
                "task": {"kind": "shell", "command": "pwd"},
                "position": {"x": -150, "y": -40},
            },
        ],
        "edges": [],
    }
    path = root / "navigation.json"
    path.write_text(json.dumps(graph))
    env = {
        "HOME": str(root),
        "WEAVE_STATE_DIR": str(root / "state"),
        "LANG": "en_US.UTF-8",
    }
    argv = [binary, "edit", path]
    if screen is Screen:
        argv.append("--text")
    with screen(argv, root, env, cols, rows) as ui:
        mode = "KITTY" if screen is Graphics else "TEXT"
        ui.find(mode)
        center = ui.find("#1")
        x, y = center
        assert "#3" not in ui.text(), ui.text()
        ui.send(b"\x1b[<65;10;10M")  # Wheel down reveals both inputs on phone.
        assert ui.find("#1") == (x, y - 3), ui.text()

        # Use the port labels in both renderers. The desktop inspector also
        # says "out", so find the one on the same row as origin's input.
        _, row = ui.find("+ in")
        ui.drag(ui.find("second"), (ui.screen.display[row].index("out"), row))
        ui.drag((x, y - 3), (x + 3, y - 4))
        ui.send(b"\x1b[<64;10;10M")  # Wheel up
        assert ui.find("#1") == (x + 3, y - 1), ui.text()
        ui.drag((1, 5), (3, 6))  # Empty canvas pans without moving any node.
        assert ui.find("#1") == (x + 5, y), ui.text()
        ui.send(b"F")
        assert ui.find("#1") == center, ui.text()

        ui.send(b"\x1b[Z")  # Backtab wraps from the first to the last node.
        assert ui.find("#3") == center, ui.text()
        ui.send(b"\t")
        assert ui.find("#1") == center, ui.text()
        for key in (b"#", b"0", b"\r"):
            ui.send(key)
        ui.find("Choose 1 through 3")
        ui.send(b"\x1b")
        assert ui.find("#1") == center, ui.text()
        for key in (b"#", b"2", b"\r"):
            ui.send(key)
        ui.find("#2")
        ui.send(b"i")
        ui.find("second ← origin.out")
        ui.send(b"\x1b")
        ui.find(mode)
        if screen is Graphics:
            assert ui.image is not None
        ui.send(b"s")
        graph["nodes"][0]["position"] = {"x": 3, "y": -1}
        graph["edges"] = [{"from": "origin.out", "to": "sink.second"}]
        saved = json.loads(path.read_bytes())
        assert saved == graph, saved
    print(
        f"PASS {cols}×{rows} {mode} reverse wire, drag, pan, wheel, focus, Tab/Backtab and #"
    )


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Python assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, default=ROOT / "target/debug/weave")
    binary = parser.parse_args().weave.resolve(strict=True)
    for cols, rows in ((38, 20), (124, 35)):
        for screen in (Screen, Graphics):
            with tempfile.TemporaryDirectory() as directory:
                exercise(binary, Path(directory), screen, cols, rows)
