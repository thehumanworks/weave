"""Bring an approved agent edit into a phone draft without dropping either version.

Review, Combine and undo must preserve the externally published bytes. Only
an explicit save of the combined draft may replace them. A competing schedule
or another save during confirmation must keep the original draft undoable.
"""

import argparse
import json
from pathlib import Path
import tempfile

from acceptance import Screen
from approval_ui import read
from browser_ui import enter_path, files, keys
from decision_input import snapshot
from graphics import Graphics
from mcp_edit import EXAMPLES, PHONE, apply, call, cli, client_for, patch_for, worksheet
from mcp_stdio import isolated_env
from triggers_ui import ESC, canvas

BASE = (EXAMPLES / PHONE).read_bytes()
HOURLY = {"id": "schedule", "kind": "schedule", "cron": "0 * * * *"}


def publish(weave, root, conflict):
    patch = patch_for(json.loads(BASE), json.loads((EXAMPLES / "review.json").read_bytes()))
    patch["add_nodes"][0]["task"]["prompt"] = "報告 λ\u202e\u001b[2J"
    if conflict:
        patch["add_triggers"] = [{**HOURLY, "cron": "15 7 * * 1"}]
    with client_for(weave, root) as client:
        client.discover()
        args = {"base": worksheet(client)["base"], **patch}
        ticket = call(client, "weave_propose", args)["proposal"]
        cli(weave, root, "approve", ticket, "--yes")
        assert apply(client, ticket)["applied"]
    return snapshot(root / PHONE)


def compare(ui, touch):
    if touch:
        files(ui, "Compare")
    else:
        ui.send(b"O")
    assert "Compare changes" in ui.screen.display[0], ui.text()
    assert "Apply" not in ui.screen.display[-2], ui.text()


def save_conflict(ui, path, saved):
    canvas(ui)
    assert "*" in ui.screen.display[0], ui.text()
    ui.send(b"s")
    ui.find("conflict")
    ui.find("O compare")
    assert snapshot(path) == saved


def combine(ui, touch):
    if touch:
        point = ui.find("Combine", last=True)
        ui.tap(point)
    else:
        ui.send(b"m")
    ui.find("Draft only")
    if touch:
        ui.tap(point)  # A repeat may scroll but must never confirm.
    assert "Apply" in ui.screen.display[-2], ui.text()


def interrupt(ui, cols, rows):
    held = ui.find("Apply", last=True)
    ui.pointer(*held)
    ui.resize(cols + 1, rows)
    ui.frame()
    ui.pointer(*held, "up")
    ui.resize(cols, rows)
    ui.frame()
    ui.send(b"y")
    ui.find("Size changed")
    ui.send(b"a")
    assert "Apply" in ui.screen.display[-2], ui.text()


def clean(ui, weave, root):
    saved = publish(weave, root, False)
    compare(ui, False)
    read(ui, "Draft", "Disk", "No draft edits", "codex", "pi.codex")
    assert "Combine" not in ui.screen.display[-2], ui.text()
    ui.send(ESC)
    ui.send(b"o")
    ui.find("Reloaded")
    assert "*" not in ui.screen.display[0] and snapshot(root / PHONE) == saved
    # The consumed edit is gone. A new proposal is bound to the reloaded bytes.
    with client_for(weave, root) as client:
        client.discover()
        args = {"base": worksheet(client)["base"], "add_triggers": [HOURLY]}
        ticket = call(client, "weave_propose", args)["proposal"]
        ui.send(b"P")
        ui.find(ticket[:8])
        ui.send(b"\r")
        ui.find("Allow", last=True)
        canvas(ui)
        apply(client, ticket, error=True, code="approval_required")
        cli(weave, root, "approve", ticket, "--revoke")
    assert snapshot(root / PHONE) == saved


def whitespace(ui, path):
    path.write_bytes(BASE + b"\n")
    saved = snapshot(path)
    save_conflict(ui, path, saved)
    compare(ui, False)
    read(ui, "Same graph", "bytes")
    combine(ui, False)
    ui.send(b"y")
    assert "*" in ui.screen.display[0] and snapshot(path) == saved, ui.text()
    ui.send(b"s")
    ui.find("Saved")
    assert json.loads(path.read_bytes()) == {**json.loads(BASE), "triggers": [HOURLY]}


def merge(ui, path, saved, touch, cols, rows):
    # The first viewport should explain what changed without any scroll.
    for item in ("Draft +1 trigger", "Disk +2 cards", "+3 wires"):
        ui.find(item)
    read(ui, "Draft", "Disk", "schedule", HOURLY["cron"], "codex", "pi.codex",
         r"報告 λ\u202e\u001b[2J", touch=touch)
    if touch:
        ui.tap("Back", last=True)
    else:
        ui.send(ESC)
    save_conflict(ui, path, saved)
    if touch:
        point = ui.find("O compare")
        ui.tap(point)
        ui.tap(point)
        ui.find("Compare changes")
        assert "Apply" not in ui.screen.display[-2] and snapshot(path) == saved
    else:
        compare(ui, False)
    ui.find("Disk +2 cards")
    ui.find("+3 wires")
    combine(ui, touch)
    if cols == 38:
        interrupt(ui, cols, rows)
    if touch:
        ui.tap("Apply", last=True)
    else:
        ui.send(b"y")
    assert "*" in ui.screen.display[0] and snapshot(path) == saved, ui.text()
    ui.send(b"z")
    # Undo must restore the old conflict base too. A save of the
    # pre-combine draft must not silently remove Codex or Pi.
    save_conflict(ui, path, saved)
    ui.send(b"y")
    if cols == 38:
        # Even after an intentional merge, another external save wins.
        path.write_bytes(saved[1] + b"\n")
        save_conflict(ui, path, snapshot(path))
        path.write_bytes(saved[1])
    ui.send(b"s")
    ui.find("Saved")
    assert json.loads(path.read_bytes()) == {**json.loads(saved[1]), "triggers": [HOURLY]}
    combined = snapshot(path)
    ui.send(b"o")
    ui.find("Reloaded")
    assert "*" not in ui.screen.display[0] and snapshot(path) == combined


def reject(ui, path, saved, touch, cols, case):
    if case == "overlap":
        assert "Combine" not in ui.screen.display[-2], ui.text()
        read(ui, "schedule", HOURLY["cron"], "15 7 * * 1")
        keys(ui, "my")
    else:
        if case == "stale":
            combine(ui, touch)
        changed = saved[1] + b"\n" if cols != 38 else b'{"version":'
        path.write_bytes(changed)
        ui.send(b"y" if case == "stale" else b"m")
        ui.find("Compare again")
        assert path.read_bytes() == changed
        path.write_bytes(saved[1])
        ui.send(b"y")  # No revival of an already refused confirmation.
    save_conflict(ui, path, saved)
    ui.send(b"z")
    assert "*" not in ui.screen.display[0], ui.text()
    keys(ui, "ybc")
    enter_path(ui, "mine.json")
    ui.find("Saved")
    assert json.loads(path.with_name("mine.json").read_bytes()) == {
        **json.loads(BASE), "triggers": [HOURLY],
    }
    assert snapshot(path) == saved


def placement(ui, path, explicit):
    keys(ui, "ait")
    ui.send(b"\r")  # Place the local input on the empty canvas.
    peer = {"id": "incoming", "task": {"kind": "text_input", "value": "Peer report"}}
    origin = {"x": 0, "y": 0}
    if explicit:
        peer["position"] = origin
    path.write_text(json.dumps({"version": 1, "nodes": [peer], "edges": []}))
    saved = snapshot(path)
    compare(ui, False)
    if explicit:
        ui.find("overlaps")
        assert "Combine" not in ui.screen.display[-2], ui.text()
        keys(ui, "my")
        save_conflict(ui, path, saved)
        ui.send(b"z")
        assert "*" not in ui.screen.display[0] and snapshot(path) == saved
    else:
        read(ui, "Combined cards", "incoming (0, 7)")
        keys(ui, "my")
        assert snapshot(path) == saved
        ui.send(b"s")
        peer["position"] = {"x": 0, "y": 7}
        nodes = json.loads(path.read_bytes())["nodes"]
        assert len(nodes) == 2 and nodes[0] == peer and nodes[1]["position"] == origin, nodes
        ui.find("incoming")


def exercise(weave, root, screen, cols, rows, case):
    path = root / PHONE
    layout = case in ("place", "collision")
    path.write_bytes(b'{"version":1,"nodes":[],"edges":[]}' if layout else BASE)
    touch = screen is Graphics
    flags = [] if touch else ["--text"]
    if cols < 124:
        flags.append("--mobile")
    (root / "bin").mkdir()
    git = root / "bin/git"
    git.write_text("#!/bin/sh\n: > launched\nexit 1\n")
    git.chmod(0o700)
    env = {**isolated_env(root), "PATH": str(root / "bin"), "TERM": "xterm-256color"}
    with screen([weave, "edit", *flags, PHONE], root, env, cols, rows) as ui:
        if layout:
            placement(ui, path, case == "collision")
        elif case == "clean":
            clean(ui, weave, root)
        else:
            keys(ui, "Tsh")  # A local, unsaved hourly trigger.
            canvas(ui)
            assert "*" in ui.screen.display[0] and path.read_bytes() == BASE, ui.text()
            if case == "whitespace":
                whitespace(ui, path)
            else:
                saved = publish(weave, root, case == "overlap")
                compare(ui, touch)
                if case == "merge":
                    merge(ui, path, saved, touch, cols, rows)
                else:
                    reject(ui, path, saved, touch, cols, case)
    assert not (root / "launched").exists()
    assert not (root / "state/weave.sqlite3").exists()
    assert not list((root / "state/mcp-approvals").glob("*"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve(strict=True)
    for screen in (Screen, Graphics):
        for cols, rows in ((22, 9), (38, 20), (124, 35)):
            cases = ["merge", "overlap", "stale", "stale_before"]
            if cols == 22:
                cases.append("whitespace")
            elif cols == 124:
                cases += ["clean", "place", "collision"]
            for case in cases:
                with tempfile.TemporaryDirectory(prefix="weave-draft-") as folder:
                    exercise(weave, Path(folder).resolve(), screen, cols, rows, case)
            print(f"PASS {screen.__name__} {cols}×{rows} draft merge, conflict and stale review")
