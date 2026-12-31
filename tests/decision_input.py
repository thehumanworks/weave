"""A held key must end at a file switch. Every paste must disarm a held tap."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import select
import tempfile
from time import monotonic

from acceptance import Screen
from approval_ui import confirm, detail, editor, propose, submit
from browser_ui import choose, keys
from graphics import Graphics
from mcp_edit import apply, client_for
from mcp_triggers import FILE, HERE
from triggers_ui import ESC, canvas, replace

LIMIT = 4 * 1024 * 1024
WARNING = "Paste over 4 MiB"
MARKER = "paste-marker"


def document(*names, rollback=False):
    nodes = [
        {"id": name, "task": {"kind": "text_input", "value": name},
         "position": {"x": 1, "y": 2 + 8 * i}}
        for i, name in enumerate(names)
    ]
    graph = {"version": 1}
    if rollback:
        graph["on_failure"] = "rollback"
    graph.update(nodes=nodes, edges=[])
    return (json.dumps(graph, indent=2) + "\n").encode()


def snapshot(path):
    return path.stat().st_ino, path.read_bytes()


def switch(weave, root, screen, cols, rows, key):
    source = root / FILE
    source.write_bytes(document("original"))
    before = snapshot(source)
    target = root / "other.json"
    target.write_bytes(document("first", "second"))
    untouched = snapshot(target)
    with editor(weave, root, screen, cols, rows) as ui:
        keys(ui, " bbo")  # Toggle rollback, then Files → Open.
        choose(ui, target.name)
        ui.find("Unsaved edits")
        ui.send(key)
        ui.find("Menu", last=True)
        switched = snapshot(source)
        if key == b"s":
            assert switched[1] == document("original", rollback=True)
        else:
            assert switched == before
        for _ in range(3):
            ui.send(key)
            assert snapshot(source) == switched
            # Even a byte-identical save would have replaced the inode.
            assert snapshot(target) == untouched, "held Save rewrote the opened file"
            assert "*" not in ui.screen.display[0], ui.text()
        ui.send(b"e")
        assert "Edit first" in ui.screen.display[0], ui.text()
        ui.send(ESC)
        ui.tap("Menu", last=True)
        ui.find("Workflow")
        ui.tap("Back", last=True)
        ui.tap("Save", last=True)
        ui.find("Saved")
    assert snapshot(source) == switched
    assert target.read_bytes() == untouched[1]


def interrupt(ui, label, size):
    point = ui.find(label, last=True)
    ui.pointer(*point)
    # Include literal key-like bytes and a marker at both ends. Neither a
    # prefix nor the last byte may escape into the field or act as a key.
    marker = MARKER.encode()
    body = marker + b"x" * (size - 2 * len(marker) - 2) + marker + b"\ry"
    data = memoryview(b"\x1b[200~" + body + b"\x1b[201~")
    deadline = monotonic() + 10
    os.set_blocking(ui.master, False)
    try:
        while data:
            remaining = deadline - monotonic()
            assert remaining > 0 and select.select([], [ui.master], [], remaining)[1]
            try:
                data = data[os.write(ui.master, data):]
            except BlockingIOError:
                continue
    finally:
        os.set_blocking(ui.master, True)
    # Queue release even if the terminal dropped the paste event entirely.
    ui.pointer(*point, "up")
    notice = WARNING in ui.text()
    assert MARKER not in ui.text()
    if size == LIMIT or notice:
        ui.frame(deadline)  # Consume the release after the paste frame.
    assert MARKER not in ui.text()
    return notice


def save_copy(weave, root, screen, cols, rows):
    source = root / FILE
    source.write_bytes(document("original"))
    before = snapshot(source)
    target = root / "first"
    with editor(weave, root, screen, cols, rows) as ui:
        keys(ui, " b c")
        replace(ui, target.name)
        ui.send(b"\x1b[D")
        warning = interrupt(ui, "Apply", LIMIT + 1)
        assert not target.exists(), "held Apply published the previous destination"
        assert warning, ui.text()
        ui.find("first")
        ui.send(b"!")
        ui.tap("Apply", last=True)
        ui.find("Saved")
    assert snapshot(source) == before and not target.exists()
    assert (root / "firs!t").read_bytes() == document("original", rollback=True)


def grant(weave, root, screen, cols, rows):
    path = root / FILE
    path.write_bytes(HERE)
    before = snapshot(path)
    with client_for(weave, root, filename=FILE) as client:
        client.discover()
        proposal = propose(client)
        ticket = proposal["proposal"]
        store = root / "state/mcp-approvals" / ticket
        pending = snapshot(store)
        with editor(weave, root, screen, cols, rows) as ui:
            detail(ui, ticket, False)
            confirm(ui, False)
            for size in (LIMIT, LIMIT + 1):
                warning = interrupt(ui, "Grant", size)
                assert snapshot(store) == pending, "held Grant authorized the proposal"
                assert warning == (size > LIMIT), ui.text()
                apply(client, ticket, error=True, code="approval_required")
                assert snapshot(path) == before
            submit(ui, True)
            assert snapshot(path) == before
            assert apply(client, ticket)["applied"]
            assert hashlib.sha256(path.read_bytes()).hexdigest() == proposal["result"]
            assert not store.exists()
            apply(client, ticket, error=True)
            canvas(ui)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    binary = parser.parse_args().weave.resolve(strict=True)
    for renderer in (Screen, Graphics):
        for width, height in ((22, 9), (38, 20), (124, 35)):
            cases = [(switch, b"s"), (switch, b"d")]
            if (renderer, width) in ((Screen, 22), (Graphics, 124)):
                cases.extend([(save_copy,), (grant,)])
            for case, *args in cases:
                with tempfile.TemporaryDirectory(prefix="weave-decisions-") as folder:
                    work = Path(folder).resolve()
                    (work / "bin").mkdir()
                    case(binary, work, renderer, width, height, *args)
                    assert not (work / "state/weave.sqlite3").exists()
                print(f"PASS {renderer.__name__} {width}×{height} {case.__name__}", *args)
