"""From an empty file, inspect an offline trigger workflow with keys or taps.

Choosing Event report must be one undoable draft change. Opening or
cancelling a starter, a repeated touch, and undo or redo must never start a
task or publish a file. A concurrent writer must survive explicit Save.
"""

import argparse
import json
from pathlib import Path
import tempfile

from acceptance import ROOT
from browser_ui import choose, enter_path, keys
from inspect_inputs import Clipboard, Kitty
from mcp_handoff import cli
from mcp_stdio import isolated_env
from triggers_ui import ESC, cancel_drag, canvas, review, triggers

REPORT = json.loads((ROOT / "examples/triggers.json").read_bytes())
AGENTS = json.loads((ROOT / "examples/review.json").read_bytes())


def open_starters(ui, touch):
    target = ui.find("Starters")
    if touch:
        cancel_drag(ui, target)
        assert "Menu" in ui.screen.display[-2], ui.text()
        ui.tap(target)
        ui.tap(target)  # Repeating the entry tap must not choose a starter.
    else:
        keys(ui, "SS")
    assert "Starters" in ui.screen.display[0], ui.text()
    ui.find("Event report")
    ui.find("Agent review")
    assert "Offline" in ui.screen.display[3], ui.text()
    assert any(warning in ui.screen.display[5] for warning in ("$", "cost", "charges")), ui.text()
    assert "Run" not in ui.screen.display[-2], ui.text()


def insert(ui, touch, *, agents=False):
    open_starters(ui, touch)
    if touch:
        target = ui.find("Agent review" if agents else "Event report")
        ui.tap(target)
        ui.tap(target)  # Including on a phone with just two menu rows.
        canvas(ui)
    else:
        ui.send(b"2" if agents else b"1")
    assert "Menu" in ui.screen.display[-2] and "*" in ui.screen.display[0], ui.text()
    ui.send(b"S")
    assert "Menu" in ui.screen.display[-2] and "Starters" not in ui.text(), ui.text()


def inspect_sample(ui, mobile, touch):
    if touch:
        ui.tap("Run", last=True)
    else:
        ui.send(b"r")
    ui.wait_for("Run complete", timeout=8)
    assert "SaveView" not in ui.screen.display[-2], ui.text()
    if mobile and touch:
        ui.tap("↓", last=True)
        ui.tap("received", last=True)  # The input also names its destination.
    else:
        ui.send(b"\r")
        if "received" not in "".join(ui.screen.display[1:3]):
            ui.send(b"\t")
    ui.find("json_output")
    # Five rows at 22×9 must show both which result and its first data.
    ui.find("succeeded")
    ui.find("Attempt 1")
    ui.find("OUTPUT")
    ui.find('{"kind"')
    if touch:
        ui.tap("More" if "More" in ui.screen.display[-2] else "Blocks", last=True)
        ui.tap("Saved inputs")
        ui.tap("event.out")
        ui.tap("Copy", last=True)
    else:
        ui.send(b"b")
        ui.find("event.out")
        keys(ui, "\rc")
    assert json.loads(ui.copied) == REPORT["nodes"][0]["task"]["value"]
    canvas(ui)


def cancel(ui, path, touch):
    cols, rows = ui.screen.columns, ui.screen.lines
    open_starters(ui, touch)
    if cols == 38:
        held = ui.find("Event report")
        ui.pointer(*held)
        for size in ((22, 9), (124, 35), (cols, rows)):
            ui.resize(*size)
            ui.frame()
            if size == (22, 9):
                ui.pointer(*held, "up")
            ui.find("Event report")
            ui.find("Agent review")
    if touch:
        # At 22×9 the right half of a centered Back label used to
        # cover the blank canvas Save button after the first tap.
        x, y = ui.find("Back", last=True)
        ui.tap((x + 2, y))
        ui.tap((x + 2, y))
        assert not path.exists() and not (path.parent / "state/weave.sqlite3").exists(), ui.text()
        canvas(ui)
    else:
        ui.send(ESC)
    assert "*" not in ui.screen.display[0] and "Menu" in ui.screen.display[-2], ui.text()


def report(ui, path, touch):
    insert(ui, touch)
    ui.send(b"z")
    ui.find("Starters")
    assert "*" not in ui.screen.display[0], ui.text()
    ui.send(b"y")
    assert "*" in ui.screen.display[0], ui.text()
    if touch:
        triggers(ui)
        choose(ui, "weekday")
        choose(ui, "Review")
    else:
        keys(ui, "T1")
        assert "Trigger · weekday" in ui.screen.display[0], ui.text()
        ui.send(b"r")
    for label in ("Draft", "07:15 UTC", "Event → event", "Back ×3 then Save"):
        ui.find(label)
    for title in ("Trigger · weekday", "Triggers · 2", "Save"):
        if touch:
            ui.tap("Back", last=True)
        else:
            ui.send(ESC)
        ui.find(title)
    assert "Save" in ui.screen.display[-2], ui.text()
    assert not path.exists() and not (path.parent / "state/weave.sqlite3").exists()
    if touch:
        ui.tap("Save", last=True)
    else:
        ui.send(b"s")
    ui.find("Saved")
    raw = path.read_bytes()
    assert json.loads(raw) == REPORT
    keys(ui, "T2")
    assert "Trigger · inbox" in ui.screen.display[0], ui.text()
    review(ui, "POST /hooks/inbox", "Event → event", saved=True, touch=touch)
    canvas(ui)
    assert not (path.parent / "state/weave.sqlite3").exists()
    assert [node["task"]["kind"] for node in REPORT["nodes"]] == ["json_input", "json_output"]
    assert "path" not in REPORT["nodes"][1]["task"]
    inspect_sample(ui, ui.screen.columns < 124, touch)
    assert path.read_bytes() == raw


def protect(root, editor, touch):
    path = root / "review.json"
    with editor(path) as ui:
        insert(ui, touch, agents=True)
        assert not path.exists() and not (root / "state/weave.sqlite3").exists()
        human = b'{"version":1,"nodes":[],"edges":[],"on_failure":"rollback"}\n'
        path.write_bytes(human)
        ui.send(b"s")
        ui.find("Name taken · b c copy")
        assert path.read_bytes() == human
        keys(ui, "bc")
        rescued = root / "rescued.json"
        enter_path(ui, rescued)
        actual = json.loads(rescued.read_bytes())
        for node, original in zip(actual["nodes"], AGENTS["nodes"]):
            assert "position" in node
            if "position" not in original:
                del node["position"]
        assert actual == AGENTS and path.read_bytes() == human
    assert not (root / "state/weave.sqlite3").exists()
    # Empty-looking workflows can still hold saved policy or unsaved triggers.
    with editor(path) as ui:
        assert "Starters" not in ui.text(), ui.text()
        ui.send(b"S")
        assert "Menu" in ui.screen.display[-2] and path.read_bytes() == human, ui.text()
    schedule = root / "weekdays.json"
    with editor(schedule) as ui:
        keys(ui, "Tsw")
        canvas(ui)
        assert "Starters" not in ui.text(), ui.text()
        keys(ui, "Ss")
        assert json.loads(schedule.read_bytes())["triggers"] == [
            {"kind": "schedule", "id": "schedule", "cron": "0 9 * * 1-5"}
        ]


def exercise(weave, root, screen, cols, rows):
    (root / "bin").mkdir()
    env = {**isolated_env(root), "PATH": str(root / "bin"), "TERM": "xterm-256color",
           "SSH_TTY": "/dev/test"}
    flags = ["--text"] if screen is Clipboard else []
    if cols < 124:
        flags.append("--mobile")

    def editor(path):
        return screen([weave, "edit", *flags, path], root, env, cols, rows)

    if (screen, cols) in ((Clipboard, 124), (Kitty, 22)):
        protect(root, editor, screen is Kitty)
    path = root / "report.json"
    with editor(path) as ui:
        cancel(ui, path, screen is Kitty)
        report(ui, path, screen is Kitty)
    runs = cli(weave, root, env, "runs", "--json", structured=True)
    assert len(runs) == 1 and "trigger" not in runs[0], runs
    saved = cli(weave, root, env, "show", runs[0]["run_id"], "--json", structured=True)
    assert saved["success"] and saved["nodes"]["received"]["output"].encode() == ui.copied


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", required=True, type=Path)
    weave = parser.parse_args().weave.resolve(strict=True)
    for screen in (Clipboard, Kitty):
        for cols, rows in ((22, 9), (38, 20), (124, 35)):
            with tempfile.TemporaryDirectory(prefix="weave-starter-") as tmp:
                exercise(weave, Path(tmp).resolve(), screen, cols, rows)
            print(f"PASS {screen.__name__} {cols}×{rows} offline starter")
