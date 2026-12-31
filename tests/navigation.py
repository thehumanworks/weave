"""Exercise canvas gestures on phone and desktop PTYs in text and Kitty modes."""

import argparse
import json
import sys
import tempfile
from pathlib import Path

from acceptance import ROOT, Screen
from graphics import Graphics


def editor(binary, path, screen, cols, rows, *options):
    env = {
        "HOME": str(path.parent),
        "WEAVE_STATE_DIR": str(path.parent / "state"),
        "LANG": "en_US.UTF-8",
    }
    argv = [binary, "edit", path, *options]
    if screen is Screen:
        argv.append("--text")
    return screen(argv, path.parent, env, cols, rows)


def cramped_flow(binary, root, screen):
    for name in ["empty", "repeat"]:
        path = root / f"{name}.json"
        before = ((ROOT / "examples/repeat.json").read_bytes() if name == "repeat"
                  else b'{"version":1,"nodes":[],"edges":[]}')
        path.write_bytes(before)
        with editor(binary, path, screen, 22, 9, "--mobile") as ui:
            ui.find("FLOW")
            add = ui.find("Add", last=True)
            assert add[1] == 7, ui.text()
            ui.tap(add)
            ui.find("Add a node")
            ui.send(b"\x1b")
            ui.tap("Menu", last=True)
            ui.find("1/")
            ui.tap("Next")
            ui.find("3/")
            ui.tap("Back", last=True)
            if name == "repeat":
                ui.tap("↓", last=True)
                ui.find("review")
                ui.tap("↑", last=True)
                ui.find("draft")
        assert path.read_bytes() == before
    print(f"PASS {screen.__name__} 22×9 Flow Add and compact menu position")


def cluster_alignment(binary, root, screen):
    # A terminal may consume a joined emoji as individual code points.
    # Its width estimate must not move the rest of the card or the next one.
    path = root / "labels.json"
    graph = json.loads((ROOT / "examples/local.json").read_bytes())

    def write_label(prefix):
        graph["nodes"][0]["task"]["value"] = prefix + " next"
        path.write_bytes(json.dumps(graph).encode())

    write_label("ZZ")
    with editor(binary, path, screen, 38, 20, "--mobile") as ui:
        _, y = ui.find("│ start")
        ui.find("ZZ next")
        # A narrow gear can leave a stale Z. A wide flag can overpaint
        # unchanged letters. Keep the joined emoji on screen for the resize.
        for prefix in ("⚙️", "🇿🇦", "👩‍💻"):
            write_label(prefix)
            ui.send(b"o")
            row = ui.screen.buffer[y + 1]
            assert row[2].data.startswith(prefix[0]), ui.text()
            assert row[3].data in ("", " "), ui.text()
            assert "".join(row[x].data for x in range(4, 9)) == " next", ui.text()
        original = path.read_bytes()
        ui.tap("↓", last=True)
        ui.resize(124, 35)
        ui.frame()
        ui.send(b"M")
        ui.send(b"\x1b[C")
        ui.send(b"q")
        ui.find("Save changes?")
        assert all("│" not in line and "─" not in line for line in ui.screen.display)
        ui.send(b"\x1b")
        ui.send(b"z")
    assert path.read_bytes() == original
    print(f"PASS {screen.__name__} joined emoji, resize and clean confirmation")


def viewport(binary, root, screen):
    path = root / "repeat.json"
    original = (ROOT / "examples/repeat.json").read_bytes()
    path.write_bytes(original)
    with editor(binary, path, screen, 38, 20, "--mobile") as ui:
        # Match card titles, since the same names also appear in edge labels.
        draft, review, publish = (
            ui.find(f"│ {name}") for name in ("draft", "review", "publish")
        )
        assert draft[1] < review[1] < publish[1], ui.text()
        ui.tap(review)
        assert "Node details" not in ui.text(), ui.text()
        ui.tap("│ review")
        ui.find("Node details")
        ui.find("review   /")
        ui.send(b"\x1b")
        for key, name in ((b"\x1b[B", "publish"), (b"\x1b[A", "review")):
            ui.send(key)
            ui.send(b"\r")
            ui.find("Node details")
            ui.find(f"{name}   /")
            ui.send(b"\x1b")

        ui.send(b"M")
        ui.find("100%")
        assert "#3" not in ui.text(), ui.text()
        for key, percent in (
            (b"+", 140),
            (b"=", 200),
            (b"-", 140),
            (b"-", 100),
            (b"-", 65),
            (b"-", 35),
            (b"0", 100),
            (b"\x1b[<80;10;10M", 140),  # Ctrl+wheel up
            (b"\x1b[<81;10;10M", 100),
            (b"f", 35),
        ):
            ui.send(key)
            assert f"{percent}%" in ui.screen.display[0], ui.text()
        for label in ("#1", "#2", "#3"):
            ui.find(label)
        if screen is Graphics:
            assert ui.image is not None
        ui.resize(124, 35)
        ui.frame()
        ui.find("35%")
        ui.resize(38, 20)
        ui.frame()
        ui.find("35%")
        ui.tap("#3")
        ui.find("100%")
        ui.find("publish")
        ui.tap("+")
        ui.find("140%")
        ui.tap("−")
        ui.find("100%")
        ui.tap("Flow")
        if screen is Graphics:
            assert ui.image is None
        ui.tap("Canvas")
        ui.find("100%")
        ui.send(b"s")
        ui.wait_for("Saved")
        assert json.loads(path.read_bytes()) == json.loads(original)
    # Keyboard appearance changes the height. Down must still select a card.
    with editor(binary, path, screen, 38, 26) as ui:
        ui.find("Canvas")
        ui.resize(38, 13)
        ui.frame()
        ui.send(b"\x1b[B")
        ui.send(b"\x1b[B")
        target = ui.find("│ review")
        ui.tap(target)
        ui.tap(target)
        ui.find("Node details")
        ui.find("review   /")
        ui.send(b"\x1b")
        ui.resize(22, 9)
        ui.frame()
        ui.find("│ review")
        ui.drag((6, 5), (6, 2))
        ui.find("│ publish")
        ui.tap("Canvas")
        for level in (140, 200):
            ui.send(b"+")
            ui.find(f"{level}%")
            ui.find("publish")
            ui.find("out")
        ui.send(b"0")
        ui.send(b"f")
        ui.send(b"\x1b[C")
        assert "*" not in ui.screen.display[0], ui.text()
    print(f"PASS {screen.__name__} mobile selection, inspection, zoom, fit and resize")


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
    with editor(binary, path, screen, cols, rows) as ui:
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
                if cols == 38:
                    cramped_flow(binary, Path(directory), screen)
                    viewport(binary, Path(directory), screen)
                    cluster_alignment(binary, Path(directory), screen)
