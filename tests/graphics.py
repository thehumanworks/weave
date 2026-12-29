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


def test(binary, root):
    graph = root / "review.json"
    graph.write_bytes((ROOT / "examples/review.json").read_bytes())
    with Graphics([binary, "edit", graph], root) as ui:
        assert ui.image is not None
        x, y = ui.find("diff         shell")
        left, top = ui.origin
        assert x - 2 == left
        width = int(ui.image["s"])
        idx = (width * ((y - top) * 20 + 10) + 5) * 4
        assert ui.rgba[idx : idx + 4] == bytes.fromhex("63e6c4ff")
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
        ui.send(b"t")
        assert ui.image is None
        ui.send(b"z")
        ui.send(b"s")
        assert json.loads(graph.read_text()) == original
        assert ui.commands == count
    print(
        "PASS Kitty probe, RGBA placement, drag, cache, display switch and late-error fallback"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, default=ROOT / "target/debug/weave")
    binary = parser.parse_args().weave.resolve(strict=True)
    with tempfile.TemporaryDirectory() as directory:
        test(binary, Path(directory))
