"""Exercise graphics discovery, image lifecycle and text fallback in a PTY."""

import argparse
import base64
import json
import re
import tempfile
import zlib
from pathlib import Path

from acceptance import ROOT, Screen

APC = re.compile(rb"\x1b_G([^\x1b]*)\x1b\\")
CANVAS = "0a0a0a"
FOCUS = "ff4149"
INK = "faf6f0"


class Graphics(Screen):
    image = None
    origin = None
    commands = 0

    def reply(self, query):
        assert b"a=q" in query and b"i=73191;" in query
        return b"\x1b_Gi=73191;OK\x1b\\" + super().reply(query)

    def decode(self, frame):
        chunks = list(APC.finditer(frame))
        assert len(chunks) == frame.count(b"\x1b_G")
        if not chunks:
            return frame
        compressed = bytearray()
        for i, chunk in enumerate(chunks):
            control, _, data = chunk[1].partition(b";")
            command = dict(part.split("=", 1) for part in control.decode().split(","))
            if command.get("a") == "d":
                assert len(chunks) == 1 and command["d"] == "I"
                assert command["i"] == self.image["i"]
                self.image = None
                break
            if i == 0:
                self.commands += 1
                match = re.search(rb"\x1b\[(\d+);(\d+)H$", frame[: chunk.start()])
                self.origin = int(match[2]) - 1, int(match[1]) - 1
                assert (
                    command["a"] == "T" and command["z"] == "-1" and command["o"] == "z"
                )
                assert (
                    command["f"] == "32" and command["p"] == "1" and command["C"] == "1"
                )
                self.image = command
            assert len(data) <= 4096
            assert command["m"] == ("0" if i + 1 == len(chunks) else "1")
            compressed.extend(base64.b64decode(data, validate=True))
        if self.image:
            w, h = int(self.image["s"]), int(self.image["v"])
            assert (w, h) == (10 * int(self.image["c"]), 20 * int(self.image["r"]))
            self.rgba = zlib.decompress(compressed)
            assert len(self.rgba) == w * h * 4 and set(self.rgba[3::4]) == {255}
        return APC.sub(b"", frame)


def text_focus(ui, title):
    x, y = ui.find(title)
    row = ui.screen.buffer[y]
    assert row[x].fg == INK, row[x]
    rim = row[x - 2]
    assert (rim.data, rim.fg) == ("│", FOCUS), rim


def focused_badge(ui, label):
    x, y = ui.find(label)
    badge = ui.screen.buffer[y][x]
    assert (badge.fg, badge.bg) == (CANVAS, FOCUS), badge
    return x, y


def assert_backing(ui, x, y, count, rgb):
    left, top = ui.origin
    width = int(ui.image["s"])
    for dy in range(20):
        row = (y - top) * 20 + dy
        start = (width * row + (x - left) * 10) * 4
        expected = bytes.fromhex(rgb + "ff") * (10 * count)
        assert ui.rgba[start : start + len(expected)] == expected, (x, y, dy, rgb)


def test(binary, root):
    graph = root / "review.json"
    graph.write_bytes((ROOT / "examples/review.json").read_bytes())
    env = {"HOME": str(root), "WEAVE_STATE_DIR": str(root / "state")}
    for terminal in (Screen, Graphics):
        with terminal([binary, "edit", "--mobile", graph], root, env, 38, 20) as ui:
            ui.find("FLOW")
            text_focus(ui, "diff")
            x, y = focused_badge(ui, "#1")
            ui.tap("↓", last=True)
            assert ui.screen.buffer[y][x].bg != FOCUS
            ui.resize(22, 9)
            ui.wait_for("2 of 4")
            focused_badge(ui, "#2")
            ui.send(b"\x1b[A")
            text_focus(ui, "diff")
    with Graphics([binary, "edit", graph], root, env, 90, 19) as ui:
        for scale in ("65%", "35%"):
            ui.send(b"-")
            ui.find(scale)
            x, y = focused_badge(ui, "#1")
            assert_backing(ui, x, y, 2, FOCUS)
            # At overview sizes text fills the last row and first column.
            for label in (("diff", "ready") if scale == "65%" else ("diff",)):
                x, y = ui.find(label)
                assert_backing(ui, x, y, len(label), ui.screen.buffer[y][x].bg)
    with Graphics([binary, "edit", graph], root, env) as ui:
        assert ui.image is not None
        bx, by = focused_badge(ui, "#1")
        x, y = ui.find("diff         shell")
        assert ui.screen.buffer[y][x].fg == INK
        assert ui.screen.buffer[y][0].bg == CANVAS
        left, top = ui.origin
        assert x - 2 == left
        width = int(ui.image["s"])
        idx = (width * ((y - top) * 20 + 10) + 5) * 4
        # Just outside the rounded corner and halfway down its left rim.
        assert ui.rgba[:4] == bytes.fromhex(CANVAS + "ff")
        assert ui.rgba[idx : idx + 4] == bytes.fromhex(FOCUS + "ff")
        # Kitty z=-1 covers cell backgrounds. Check the entire area beneath
        # both black glyphs of "#1", including rows above and below the rim.
        assert_backing(ui, bx, by, 2, FOCUS)
        assert ui.commands == 1
        ui.send(b"s")
        assert ui.commands == 1
        original = json.loads(graph.read_text())
        ui.send(b"i")
        assert ui.image is None
        ui.send(b"\x1b")
        assert ui.image is not None
        ui.send(b"t")
        ui.send(b"o")
        ui.find("TEXT")
        assert ui.image is None
        text_focus(ui, "diff         shell")
        ui.tap("TEXT")
        assert ui.image is not None
        ui.pointer(x + 1, y)
        # Multiple SGR drags can arrive in a single read over SSH. Require
        # the last preview without replaying every obsolete bitmap.
        count = ui.commands
        moves = [x + 1 + (i % 9) for i in range(72)]
        burst = b"".join(f"\x1b[<32;{px + 1};{y + 1}M".encode() for px in moves)
        ui.send(burst + f"\x1b[<32;{x + 4};{y + 2}M".encode())
        ui.wait_for(lambda t: t.splitlines()[y + 1].find("diff         shell") == x + 2)
        assert 0 < ui.commands - count < len(moves)
        ui.pointer(x + 3, y + 1, "up")
        # An emulator can accept the protocol yet draw it incorrectly.
        # Switch renderer without reopening or disturbing the unsaved move.
        ui.tap("KITTY")
        ui.find("TEXT")
        ui.find("●")
        assert ui.image is None
        ui.send(b"t")
        ui.find("KITTY")
        assert ui.image is not None
        ui.send(b"s")
        moved = json.loads(graph.read_text())
        pos = original["nodes"][0]["position"]
        assert moved["nodes"][0]["position"] == {"x": pos["x"] + 2, "y": pos["y"] + 1}
        assert moved["edges"] == original["edges"]
        # An upload failure can arrive after successful discovery.
        count = ui.commands
        ui.send(f"\x1b_Gi={ui.image['i']},p=1;ENOMEM\x1b\\".encode())
        ui.wait_for("TEXT")
        assert ui.image is None
        ui.find("●")
        text_focus(ui, "diff         shell")
        ui.send(b"t")
        assert ui.image is None
        ui.send(b"z")
        ui.send(b"s")
        assert json.loads(graph.read_text()) == original
        assert ui.commands == count
    print(
        "PASS Flow and Canvas colors, Kitty probe, RGBA placement, drag, cache, "
        "display switch and late-error fallback"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, default=ROOT / "target/debug/weave")
    binary = parser.parse_args().weave.resolve(strict=True)
    with tempfile.TemporaryDirectory() as directory:
        test(binary, Path(directory))
