"""A second tap on Quit, a file or Apply must never dispose of a draft."""

import argparse
import json
from pathlib import Path
import tempfile

from acceptance import ROOT, Screen
from browser_ui import enter_path, keys
from graphics import Graphics
from mcp_stdio import isolated_env
from triggers_ui import cancel_drag, canvas, replace

BLANK = b'{"version":1,"nodes":[],"edges":[]}\n'
REPORT = json.loads((ROOT / "examples/triggers.json").read_bytes())
CASES = ("open", "reload", "new", "quit", "save_quit", "conflict")


def row(ui, label):
    for _ in range(32):
        for y, text in enumerate(ui.screen.display[2:-3], 2):
            if label in text:
                return text.index(label), y
        ui.tap("Next", last=True)
    raise AssertionError(ui.text())


def request(ui, case, other):
    if case == "open":
        keys(ui, "bo")
        return row(ui, other.name)
    if case == "new":
        keys(ui, "bn")
        replace(ui, "new.json")
        x, y = ui.find("Apply", last=True)
        return x + 2, y
    ui.tap("Menu", last=True)
    return row(ui, "Quit" if "quit" in case else "Reload file")


def choices(ui):
    top = "\n".join(ui.screen.display[:2])
    assert "Save" in top and "Discard" in top, ui.text()
    assert "Back" in ui.screen.display[-2], ui.text()


def files(work):
    # An accidental second save can republish identical bytes.
    return {p.name: (p.stat().st_ino, p.read_bytes()) for p in work.iterdir()}


def exercise(weave, root, screen, cols, rows, case):
    work = root / "work"
    work.mkdir()
    (root / "bin").mkdir()
    draft, new = work / "draft.json", work / "new.json"
    if case in ("reload", "conflict"):
        draft.write_bytes(BLANK)
    # Place the target on the second or third visible row of page two.
    # Previously, another tap here selected Save or Discard immediately.
    if case == "open":
        for i in range({22: 1, 38: 7, 124: 15}[cols]):
            other = work / f"b{i:02}.json"
            other.write_bytes(BLANK)
    else:
        other = None
    snapshot = files(work)
    env = {**isolated_env(root), "TERM": "xterm-256color", "PATH": str(root / "bin")}
    args = [weave, "edit"]
    if screen is Screen:
        args.append("--text")
    if cols < 124:
        args.append("--mobile")
    with screen([*args, draft], work, env, cols, rows) as ui:
        keys(ui, "S1")
        assert "*" in ui.screen.display[0], ui.text()
        point = request(ui, case, other)
        ui.tap(point)
        ui.tap(point)
        assert files(work) == snapshot, ui.text()
        choices(ui)

        if case == "new":
            # A held decision is not a new confirmation after a resize.
            held = ui.find("Discard")
            ui.pointer(*held)
            ui.resize(cols + 2, rows + 1)
            ui.frame()
            ui.pointer(*held, "up")
            ui.resize(cols, rows)
            ui.frame()
            # Both top choices may move after a width change.
            # Neither their old cells nor old shortcut keys may dispose.
            ui.find("Size changed")
            ui.tap(held)
            keys(ui, "ds\r")
            ui.find("Size changed")
            assert files(work) == snapshot
            again = ui.find("Review")
            ui.tap(again)
            choices(ui)
            ui.tap(again)
            choices(ui)
        if case == "quit":
            cancel_drag(ui, ui.find("Discard"))
            choices(ui)

        # The draft and its undo history must still be present.
        ui.tap("Back", last=True)
        assert "*" in ui.screen.display[0], ui.text()
        ui.send(b"z")
        ui.find("Starters")
        ui.send(b"y")
        assert "*" in ui.screen.display[0], ui.text()
        assert files(work) == snapshot
        ui.tap(request(ui, case, other))
        choices(ui)

        if case == "conflict":
            draft.write_bytes(BLANK + b"\n")
            ui.tap("Save")
            ui.find("conflict")
            assert "Discard" not in "\n".join(ui.screen.display[:2]), ui.text()
            canvas(ui)
            keys(ui, "bc")
            enter_path(ui, "rescued.json")
            assert draft.read_bytes() == BLANK + b"\n"
            assert json.loads((work / "rescued.json").read_bytes()) == REPORT
        elif "quit" in case:
            ui.tap("Save" if case == "save_quit" else "Discard")
            # Require this choice itself to exit, before PTY cleanup can send q.
            assert ui.proc.wait(timeout=3) == 0, ui.text()
        else:
            decision = ui.find("Discard" if case == "open" else "Save")
            ui.tap(decision)
            ui.find({"reload": "Reloaded", "open": "Opened", "new": "Created"}[case])
            if case in {"new", "open"}:
                ui.find("Starters")
            published = files(work)
            ui.tap(decision)
            assert files(work) == published
            if case == "new":
                assert json.loads(new.read_bytes())["nodes"] == []
            elif case == "open":
                assert files(work) == snapshot

    if case in ("save_quit", "reload", "new"):
        assert json.loads(draft.read_bytes()) == REPORT
    elif case in ("open", "quit"):
        assert not draft.exists()
    assert not (root / "state/weave.sqlite3").exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--weave", type=Path, required=True)
    binary = parser.parse_args().weave.resolve(strict=True)
    for renderer in (Screen, Graphics):
        for width, height in ((22, 9), (38, 20), (124, 35)):
            for action in CASES:
                with tempfile.TemporaryDirectory() as folder:
                    exercise(binary, Path(folder).resolve(), renderer, width, height, action)
            print(f"PASS {renderer.__name__} {width}×{height} deliberate draft decisions")
