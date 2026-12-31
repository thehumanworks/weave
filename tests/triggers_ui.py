"""Author and review unarmed triggers on real PTYs without a runner."""

import argparse
import json
import shlex
import subprocess
import tempfile
from pathlib import Path

from acceptance import Screen
from browser_ui import choose, keys
from graphics import Graphics
from inspect_inputs import Clipboard, Kitty
from mcp_stdio import isolated_env

ESC = b"\x1b"
WEEKDAYS = "0 9 * * 1-5"
GRAPH = {
    "version": 1,
    "nodes": [
        {"id": "payload", "task": {"kind": "json_input", "value": {"draft": 17}},
         "position": {"x": 0, "y": 0}},
        {"id": "sink", "task": {"kind": "json_output", "path": "unexpected.json"},
         "position": {"x": 29, "y": 0}},
        {"id": "note", "task": {"kind": "text_input", "value": "Unrelated note"},
         "position": {"x": 0, "y": 9}},
    ],
    "edges": [{"from": "payload.out", "to": "sink.in"}],
}


def canvas(ui, *, touch=False):
    for _ in range(5):
        if "Menu" in ui.screen.display[-2]:
            return
        if touch:
            ui.tap("Back", last=True)
        else:
            ui.send(ESC)
    raise AssertionError(ui.text())


def cancel_drag(ui, target):
    ui.pointer(*target)
    ui.pointer(0, 0, "drag")
    ui.pointer(*target, "drag")
    ui.pointer(*target, "up")


def triggers(ui):
    ui.tap("Menu", last=True)
    rows = ui.screen.display
    assert "Runs & recovery" in rows[2] and "Triggers" in rows[4], ui.text()
    assert rows[4].strip().startswith("T "), ui.text()
    target = (rows[4].index("Triggers"), 5)  # Lower half of the two-row target.
    cancel_drag(ui, target)
    ui.find("Workflow")
    ui.tap(target)
    rows = ui.screen.display
    assert "Schedule" in rows[2] and "Webhook" in rows[4], ui.text()
    assert rows[2].strip().startswith("s ") and rows[4].strip().startswith("w "), ui.text()
    if isinstance(ui, Graphics):
        assert ui.image is None


def discovery(ui, mobile):
    for flow in (mobile, not mobile):
        mode = "FLOW" if flow else "KITTY" if isinstance(ui, Graphics) else "TEXT"
        ui.find(mode)
        triggers(ui)
        canvas(ui, touch=True)
        ui.find(mode)
        if isinstance(ui, Graphics):
            assert (ui.image is None) == flow
        ui.send(b"M")


def replace(ui, value):
    ui.send(b"\x15")
    ui.send(b"\x1b[200~" + value.encode() + b"\x1b[201~")


def invalid(ui, value):
    replace(ui, value)
    hint = ui.screen.display[-3]
    ui.send(b"\r")
    ui.find("Apply", last=True)
    ui.find(value)
    error = ui.screen.display[-3]
    assert error.strip() and error != hint, ui.text()


def review(ui, *details, touch=True, saved=False):
    if touch:
        choose(ui, "Review")
    else:
        ui.find("Review")
        ui.send(b"r")
        ui.send(b"y")  # A read-only preview cannot accept a confirmation.
    assert "Apply" not in ui.screen.display[-2], ui.text()
    # The narrowest terminal has just five body rows above its controls.
    first = "".join("".join(ui.screen.display[1:6]).split())
    for label in ("Saved" if saved else "Draft", "foreground", *details):
        assert "".join(label.split()) in first, (label, ui.text())
    previous = None
    for _ in range(32):
        body = "".join("".join(ui.screen.display[1:-3]).split())
        if "weavelisten" in body:
            break
        assert body != previous, ui.text()
        previous = body
        ui.tap("Down", last=True)
    else:
        raise AssertionError(ui.text())
    if touch:
        ui.tap("Back", last=True)
    else:
        ui.send(ESC)
    ui.find("Review")
    ui.find("Event input")


def event_input(ui, choice):
    choose(ui, "Event input")
    ui.find("None")
    ui.find("payload")
    assert "Next" not in ui.screen.display[-2], ui.text()
    for other in ("sink", "note"):
        assert other not in ui.text(), ui.text()
    choose(ui, choice)


def saved(path, *triggers):
    raw = path.read_bytes()
    actual = json.loads(raw)
    stored = actual.pop("triggers", [])
    assert stored == list(triggers), (stored, triggers)
    assert actual == GRAPH, actual
    return raw


def phone(ui, path):
    original = path.read_bytes()
    triggers(ui)
    ui.tap("Schedule")
    ui.find("Hourly")
    ui.tap("Weekdays")
    review(ui, "09:00 UTC", "No event passed")
    canvas(ui, touch=True)
    ui.find("FLOW")

    triggers(ui)
    ui.tap("Webhook")
    ui.find("webhook")
    apply = ui.find("Apply", last=True)
    cancel_drag(ui, apply)
    ui.find("Apply", last=True)
    ui.tap(apply)
    ui.find("Review")
    ui.tap(apply)  # Repeating the field tap must never save or start a run.
    canvas(ui, touch=True)
    triggers(ui)
    choose(ui, "webhook")
    event_input(ui, "payload")
    canvas(ui, touch=True)
    triggers(ui)
    choose(ui, "webhook")
    review(ui, "POST /hooks/webhook", "Event → payload")
    canvas(ui, touch=True)
    assert path.read_bytes() == original
    ui.tap("Save", last=True)
    ui.find("Saved")
    first = saved(
        path,
        {"id": "schedule", "kind": "schedule", "cron": WEEKDAYS},
        {"id": "webhook", "kind": "webhook", "input": "payload"},
    )

    # Put the repair itself in the first row on the smallest screen.
    keys(ui, "Tsc")
    invalid(ui, "60 24 * * *")
    ui.find("minute 0–59")
    invalid(ui, "0 9 * * MON-FRI")
    ui.find("weekday 0–7")
    canvas(ui)
    # Selecting the same input again has no effect on status or undo history.
    triggers(ui)
    choose(ui, "webhook")
    event_input(ui, "payload")
    assert "Draft" not in ui.text(), ui.text()
    review(ui, "POST /hooks/webhook", "Event → payload", saved=True)
    canvas(ui, touch=True)
    assert "*" not in ui.screen.display[0] and path.read_bytes() == first
    keys(ui, "zT2")
    ui.find("Event input None")
    canvas(ui)
    ui.send(b"y")
    assert "*" not in ui.screen.display[0] and path.read_bytes() == first

    # A package gets a copy of the sample. Only the top-level input is eligible.
    keys(ui, "gg\r")
    assert "*" in ui.screen.display[0], ui.text()
    ui.send(b"d")
    ui.find("T · clear Event input")
    keys(ui, "T2i")
    ui.find("payload")
    assert "Next" not in ui.screen.display[-2], ui.text()
    canvas(ui)
    ui.send(b"z")
    assert "*" not in ui.screen.display[0] and path.read_bytes() == first


def resize(ui, path):
    original = path.read_bytes()
    keys(ui, "Tsc")
    ui.find(WEEKDAYS)
    invalid(ui, "0 9 31 2 *")
    replace(ui, "15 7 * * 1-5")
    apply = ui.find("Apply", last=True)
    ui.pointer(*apply)
    # Keep the same cell over Apply so only the resized gesture can cancel it.
    ui.resize(39, 20)
    ui.frame()
    ui.pointer(*apply, "up")
    for width, height in [(22, 9), (124, 35), (38, 20)]:
        ui.resize(width, height)
        ui.frame()
        ui.find("15 7 * * 1-5")
        ui.find("Apply", last=True)
    canvas(ui)
    ui.find("FLOW")
    assert "*" not in ui.screen.display[0] and path.read_bytes() == original

    keys(ui, "Tsh")
    event_input(ui, "payload")
    canvas(ui)
    ui.send(b"s")
    hourly = {"id": "schedule", "kind": "schedule", "cron": "0 * * * *"}
    first = saved(path, {**hourly, "input": "payload"})
    # Renaming a JSON input must move its event binding with its wires.
    keys(ui, "en")
    ui.find("payload")
    replace(ui, "renamed")
    keys(ui, "\rT1")
    ui.find("Event input · renamed")
    canvas(ui)
    ui.send(b"z")
    assert "*" not in ui.screen.display[0] and path.read_bytes() == first
    keys(ui, "oT")
    choose(ui, "schedule")
    ui.find("Event input · payload")
    event_input(ui, "None")
    canvas(ui)
    assert path.read_bytes() == first
    ui.send(b"s")
    saved(path, hourly)


def desktop(ui, path):
    original = path.read_bytes()
    keys(ui, " Tsc")
    ui.find(WEEKDAYS)
    invalid(ui, "0 9 15 * 2")
    replace(ui, "15 7 * * 1-5")
    ui.send(b"\r")
    ui.find("Edit schedule")
    ui.send(b"e")
    ui.find("15 7 * * 1-5")
    replace(ui, "0 */4 * * *")
    ui.send(b"\r")
    ui.find("Rename")
    ui.send(b"n")
    invalid(ui, "bad id")
    replace(ui, "digest")
    ui.send(b"\r")
    review(ui, "UTC", "No event passed", touch=False)
    canvas(ui)
    assert path.read_bytes() == original
    keys(ui, "zT")
    ui.find("schedule")
    assert "digest" not in ui.text(), ui.text()
    canvas(ui)
    keys(ui, "yT")
    ui.find("digest")
    canvas(ui)
    ui.send(b"s")
    digest = {"id": "digest", "kind": "schedule", "cron": "0 */4 * * *"}
    first = saved(path, digest)

    keys(ui, "Tw")
    invalid(ui, "digest")  # IDs are shared across both kinds.
    canvas(ui)
    assert "*" not in ui.screen.display[0]
    for confirm in (False, True):
        ui.send(b"T")
        choose(ui, "digest")
        choose(ui, "Remove")
        ui.send(b"\x1b[200~y\x1b[201~")
        ui.find("digest")
        ui.find("Back", last=True)
        if confirm:
            ui.send(b"y")
        else:
            ui.tap("Back", last=True)
        canvas(ui)
        assert ("*" in ui.screen.display[0]) == confirm, ui.text()
        assert path.read_bytes() == first
    ui.send(b"z")
    assert "*" not in ui.screen.display[0], ui.text()
    keys(ui, "ys")
    saved(path)


def many_triggers(command, path, screen, env, cols, rows):
    path = path.with_name("don't $expand 🧵.json")
    command = [*command[:-1], path]
    screen = Clipboard if screen is Screen else Kitty
    env = {**env, "SSH_TTY": "/dev/test"}
    graph = json.loads(json.dumps(GRAPH))
    triggers = graph["triggers"] = [
        {"id": f"project_{n}", "kind": "webhook", "input": "payload"}
        for n in range(1, 17)
    ]
    for n in (1, 2):
        graph["nodes"].append({
            "id": "report_for_long_project_" + str(n) + "_with_the_same_suffix",
            "task": {"kind": "json_input", "value": {}},
            "position": {"x": 0, "y": 9 + 8 * n},
        })
    path.write_text(json.dumps(graph))
    with screen(command, path.parent, env, cols, rows) as ui:
        ui.send(b"T")
        for _ in range(11):
            ui.send(b"\x1b[B")
        line = next(row for row in ui.screen.display if "project_10" in row)
        assert line.strip().startswith("a "), ui.text()
        keys(ui, "aix")
        canvas(ui)
        keys(ui, "sTg")
        ui.find("project_16")
        ui.send(b"r")
        ui.find("Copy", last=True)
        if screen is Kitty:
            ui.tap("Copy", last=True)
        else:
            ui.send(b"c")
        args = shlex.split(ui.copied.decode())
        assert args[:2] == ["weave", "listen"] and args[3:] == ["project_16"]
        assert (path.parent / args[2]).samefile(path)
        ui.send(ESC)
        ui.send(b"i")
        for _ in range(3):
            ui.send(b"\x1b[B")
        assert any(row.strip().startswith("5 ") and "report_for" in row
                   for row in ui.screen.display), ui.text()
        ui.send(b"\r")
        canvas(ui)
        ui.send(b"s")
    triggers[9].pop("input")
    triggers[15]["input"] = graph["nodes"][-1]["id"]
    assert json.loads(path.read_bytes()) == graph


def exercise(weave, path, screen, cols, rows, check):
    original = json.dumps(GRAPH).encode()
    path.write_bytes(original)
    cwd = path.parent
    (cwd / "bin").mkdir()
    env = {**isolated_env(cwd), "PATH": str(cwd / "bin"), "TERM": "xterm-256color"}
    mobile = cols < 124
    flags = [*(["--text"] if screen is Screen else []), *(["--mobile"] if mobile else [])]
    with screen([weave, "edit", *flags, path], cwd, env, cols, rows) as ui:
        discovery(ui, mobile)
        assert path.read_bytes() == original and "*" not in ui.screen.display[0]
        check(ui, path)
    many_triggers([weave, "edit", *flags, path], path, screen, env, cols, rows)
    assert not (cwd / "unexpected.json").exists()
    runs = subprocess.check_output([weave, "runs", "--json"], cwd=cwd, env=env, timeout=15)
    assert json.loads(runs) == [], runs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve()
    for screen in (Screen, Graphics):
        for cols, rows, check in [(22, 9, phone), (38, 20, resize), (124, 35, desktop)]:
            with tempfile.TemporaryDirectory(prefix="weave-triggers-") as tmp:
                exercise(weave, Path(tmp).resolve() / "test.json", screen, cols, rows, check)
            print(f"PASS {screen.__name__} {cols}×{rows} trigger drafts and review")


if __name__ == "__main__":
    main()
