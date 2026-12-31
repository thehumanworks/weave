"""Review an MCP edit locally without copying an ID or starting a run.

An explicit grant on the editor's exact saved source lets the client publish
once. Back, paste, a changed proposal or a dirty editor cannot grant it.
"""

import argparse
import hashlib
import json
from pathlib import Path
import tempfile

from acceptance import Screen
from browser_ui import choose, keys
from graphics import Graphics
from mcp_edit import apply, call, cli, client_for, worksheet
from mcp_stdio import StdioClient, isolated_env
from mcp_triggers import FILE, HERE, MONDAY, NEW, WEEKDAY
from triggers_ui import ESC, canvas, cancel_drag


def propose(client):
    return call(client, "weave_propose", {
        "base": worksheet(client)["base"],
        "add_triggers": [NEW], "update_triggers": [MONDAY], "remove_triggers": ["inbox"],
    })


def editor(weave, root, screen, cols, rows):
    flags = ["--text"] if screen is Screen else []
    if cols < 124:
        flags.append("--mobile")
    env = {**isolated_env(root), "PATH": str(root / "bin"), "TERM": "xterm-256color"}
    return screen([weave, "edit", *flags, root / FILE], root, env, cols, rows)


def proposals(ui, ticket, touch, summary="3 triggers"):
    if touch:
        ui.tap("Menu", last=True)
        assert "Workflow" in ui.screen.display[0] and "P Proposals" in ui.screen.display[0], ui.text()
        assert "Runs & recovery" in ui.text() and "Triggers" in ui.text(), ui.text()
        if len(ui.screen.display) >= 20:
            assert "Loops" in ui.text(), ui.text()
        ui.tap("Proposals")
    else:
        ui.send(b"P")
    assert "Proposals" in ui.screen.display[0], ui.text()
    # Only one of three tickets belongs to this file in this workspace.
    assert "1/1" in ui.text(), ui.text()
    row = ui.screen.display[2]
    assert "Edit" in row and ticket[:8] in row, ui.text()
    assert any(state in ui.text() for state in ("Pending", "Allowed")), ui.text()
    assert summary in ui.text(), ui.text()


def detail(ui, ticket, touch, summary="3 triggers"):
    proposals(ui, ticket, touch, summary)
    if touch:
        choose(ui, "Edit")
    else:
        ui.send(b"\r")
    controls = ui.screen.display[-2]
    assert "Revoke" in controls and "Grant" not in controls and "Apply" not in controls, ui.text()


def read(ui, *required, touch=False):
    # An ID or command can span several rows, even on a desktop after
    # resizing. Read all rows through the same visible PTY as the user.
    previous = None
    seen = []
    for _ in range(80):
        body = "".join(ui.screen.display[1:-3])
        if body == previous:
            break
        previous = body
        seen.append("".join(body.split()))
        if touch:
            ui.tap("↓" if "↓" in ui.screen.display[-2] else "Down", last=True)
        else:
            ui.send(b"\x1b[B")
    else:
        raise AssertionError(ui.text())
    for label in required:
        assert any("".join(label.split()) in page for page in seen), (label, seen)
    return seen


def confirm(ui, touch, *, revoke=False, action="edit"):
    label, key, title = (
        ("Revoke", b"x", "Revoke proposal?") if revoke else ("Allow", b"a", f"Allow one {action}?")
    )
    assert label in ui.screen.display[-2], ui.text()
    if touch:
        x, y = ui.find(label, last=True)
        target = (x + len(label) // 2, y)
        ui.tap(target)
        # The transition must not put the confirming action under this finger.
        ui.tap(target)
    else:
        ui.send(key)
    assert title in ui.screen.display[0], ui.text()
    assert ("Revoke" if revoke else "Grant") in ui.screen.display[-2], ui.text()


def submit(ui, touch, *, revoke=False):
    control, label = ("Revoke", "Revoked") if revoke else ("Grant", "Allowed once")
    x, y = ui.find(control, last=True)
    target = (x + len(control) // 2, y)
    if touch:
        ui.tap(target)
    else:
        ui.send(b"y")
    ui.find(label)
    assert "Proposals" in ui.screen.display[0], ui.text()
    ui.tap(target)
    # A second tap must not dismiss the list and expose Save or Run.
    assert "Proposals" in ui.screen.display[0], ui.text()


def create(weave, root, screen, cols, rows):
    # A new document is still absent during review. The client alone may
    # publish, and only if the name remains vacant through the final save.
    path = root / FILE
    touch = screen is Graphics
    with StdioClient(weave, root) as client:
        client.discover()
        draft = call(client, "weave_create", {"file": FILE, "document": HERE.decode()})
        ticket = draft["proposal"]
        with editor(weave, root, screen, cols, rows) as ui:
            if touch:
                ui.tap("Menu", last=True)
                ui.tap("Proposals")
                choose(ui, "Create")
            else:
                keys(ui, "P\r")
            ui.find("Create proposal")
            ui.find("2 cards · 1 wire")
            ui.find("No tasks run.")
            read(ui, "New file only", "No tasks run", "No listener starts",
                 "event.out → received.in", WEEKDAY["cron"], ticket, touch=touch)
            if touch:
                ui.tap("Allow", last=True)
            else:
                ui.send(b"a")
            ui.find("Allow new file?")
            ui.find("No listener starts.")
            if cols == 22:
                path.write_bytes(b"human save")
                ui.send(b"y")
                ui.find("Check ticket")
                assert path.read_bytes() == b"human save"
                path.unlink()
                apply(client, ticket, error=True, code="approval_required")
                choose(ui, "Create")
                ui.send(b"a")
            submit(ui, touch)
            assert not path.exists()
            result = apply(client, ticket)
            assert result["diff"] == draft["diff"]
            assert hashlib.sha256(path.read_bytes()).hexdigest() == draft["result"]
            canvas(ui)
            ui.send(b"o")
            ui.find("Reloaded")
            ui.find("event")
        assert not (root / "state" / "weave.sqlite3").exists()


def scope(weave, root):
    elsewhere = root / "other"
    elsewhere.mkdir()
    for cwd, name in ((root, "other.json"), (elsewhere, FILE)):
        (cwd / name).write_bytes(HERE)
        with StdioClient(weave, cwd, env=isolated_env(root), args=["--file", name, "--allow-edit"]) as other:
            other.discover()
            propose(other)


def mixed(weave, root, screen):
    # Choose by action and ID, independent of the listing order. No
    # weave_execute call is made, even after the run is authorized.
    store = root / "state/mcp-approvals"
    args = ["--file", FILE, "--allow-edit", "--allow-run", "--jobs", "2", "--timeout", "5"]
    with StdioClient(weave, root, args=args) as client:
        client.discover()
        base = worksheet(client)["base"]
        # Even control characters in a task are untrusted literal data.
        node = {"id": "note", "task": {"kind": "text_input", "value": "報告 λ\u202e\u001b[2J\u00ad"}}
        edit = call(client, "weave_propose", {"base": base, "add_nodes": [node]})["proposal"]
        run = call(client, "weave_preview_run", {"base": base})["proposal"]
        pending = (store / edit).read_bytes()
        with editor(weave, root, screen, 38, 20) as ui:
            ui.send(b"P")
            assert "Proposals" in ui.screen.display[0] and "1/2" in ui.text(), ui.text()
            for kind, ticket in (("Edit", edit), ("Run", run)):
                assert any(kind in row and ticket[:8] in row for row in ui.screen.display[2:-3]), ui.text()
            assert "1 card" in ui.text() and "2 jobs 5s" in ui.text(), ui.text()
            choose(ui, "Run")
            assert "Run proposal" in ui.screen.display[0], ui.text()
            read(ui, run, FILE, "Start a new run", "2 workers", "5 s", "event.out → received.in",
                 '"ticket":42', touch=True)
            confirm(ui, True, action="run")
            read(ui, run)
            submit(ui, True)
            approved = (store / run).read_bytes()
            assert json.loads(approved.splitlines()[0])["approved"] is True
            assert (store / edit).read_bytes() == pending
            assert not (root / "state/weave.sqlite3").exists() and (root / FILE).read_bytes() == HERE
            apply(client, run, error=True, code="proposal_unavailable")
            apply(client, edit, error=True, code="approval_required")
            assert (store / run).read_bytes() == approved
            choose(ui, "Run")
            assert "Allow" not in ui.screen.display[-2], ui.text()
            confirm(ui, True, revoke=True)
            submit(ui, True, revoke=True)
            assert not (store / run).exists() and (store / edit).read_bytes() == pending
            canvas(ui)
            detail(ui, edit, False, "1 card")
            read(ui, edit, r"報告 λ\u202e\u001b[2J\u00ad")
            assert (store / edit).read_bytes() == pending
            canvas(ui)
        cli(weave, root, "approve", edit, "--revoke")


def conflicts(ui, weave, client, root, touch):
    # The proposal covers saved bytes, never unsaved trigger changes.
    path = root / FILE
    store = root / "state/mcp-approvals"
    ticket = propose(client)["proposal"]
    pending = (store / ticket).read_bytes()
    keys(ui, "Tsh")
    canvas(ui)
    assert "*" in ui.screen.display[0], ui.text()
    detail(ui, ticket, touch)
    assert "Allow" not in ui.screen.display[-2], ui.text()
    ui.send(b"a")
    assert "Grant" not in ui.screen.display[-2], ui.text()
    canvas(ui)
    ui.send(b"z")
    assert "*" not in ui.screen.display[0], ui.text()
    assert (store / ticket).read_bytes() == pending

    # A detail and a refreshed list are both unarmed.
    detail(ui, ticket, touch)
    ui.send(b"y")
    assert "Edit proposal" in ui.screen.display[0], ui.text()
    confirm(ui, touch)
    keys(ui, "Py")
    assert "Proposals" in ui.screen.display[0], ui.text()
    assert (store / ticket).read_bytes() == pending
    canvas(ui)

    # A formatting-only write between preview and Grant must reject
    # consent. Even after the exact original bytes return it cannot run.
    detail(ui, ticket, touch)
    confirm(ui, touch)
    path.write_bytes(HERE + b"\n")
    ui.send(b"y")
    assert (store / ticket).read_bytes() == pending and path.read_bytes() == HERE + b"\n"
    canvas(ui)
    detail(ui, ticket, touch)
    assert "Allow" not in ui.screen.display[-2], ui.text()
    canvas(ui)
    path.write_bytes(HERE)
    apply(client, ticket, error=True, code="approval_required")

    # Replace the sole row with an identical request under a different ID.
    # Neither a stale selection nor either armed action may follow its index.
    for step in ("row", "detail", "allow", "revoke"):
        if step == "row":
            proposals(ui, ticket, touch)
        else:
            detail(ui, ticket, touch)
            if step != "detail":
                confirm(ui, touch, revoke=step == "revoke")
        cli(weave, root, "approve", ticket, "--revoke")
        replacement = propose(client)["proposal"]
        assert replacement != ticket
        pending = (store / replacement).read_bytes()
        ui.send({"row": b"\r", "detail": b"a"}.get(step, b"y"))
        if step == "row":
            assert "Allow" not in ui.screen.display[-2], ui.text()
        if step == "detail" and "Grant" in ui.screen.display[-2]:
            # A deferred recheck on confirmation must still pin the old ID.
            read(ui, ticket)
            ui.send(b"y")
        assert (store / replacement).read_bytes() == pending
        apply(client, replacement, error=True, code="approval_required")
        ticket = replacement
        canvas(ui)

    # Either an unapproved or an already approved request can be revoked.
    for approved in (False, True):
        if approved:
            ticket = propose(client)["proposal"]
            cli(weave, root, "approve", ticket, "--yes")
        detail(ui, ticket, touch)
        if approved:
            assert "Allow" not in ui.screen.display[-2], ui.text()
        confirm(ui, touch, revoke=True)
        read(ui, ticket, touch=touch)
        submit(ui, touch, revoke=True)
        assert not (store / ticket).exists() and path.read_bytes() == HERE
        apply(client, ticket, error=True, code="proposal_unavailable")
        canvas(ui)


def exercise(weave, root, screen, cols, rows):
    path = root / FILE
    graph = json.loads(HERE)
    assert [n["task"]["kind"] for n in graph["nodes"]] == ["json_input", "json_output"]
    assert "path" not in graph["nodes"][1]["task"]
    path.write_bytes(HERE)
    (root / "bin").mkdir()
    scope(weave, root)
    if cols == 38:
        mixed(weave, root, screen)
    with client_for(weave, root, filename=FILE) as client:
        client.discover()
        if cols == 22:
            with editor(weave, root, screen, cols, rows) as ui:
                conflicts(ui, weave, client, root, screen is Screen)
        proposal = propose(client)
        ticket = proposal["proposal"]
        saved_ticket = root / "state/mcp-approvals" / ticket
        pending = saved_ticket.read_bytes()
        apply(client, ticket, error=True, code="approval_required")
        with editor(weave, root, screen, cols, rows) as ui:
            touch = screen is Graphics
            ui.find("FLOW" if cols < 124 else "KITTY" if touch else "TEXT")
            detail(ui, ticket, touch)
            assert "Edit proposal" in ui.screen.display[0], ui.text()
            if cols == 38:
                for size in ((22, 9), (124, 35), (cols, rows)):
                    ui.resize(*size)
                    ui.frame()
                    assert "Edit proposal" in ui.screen.display[0], ui.text()
            pages = read(ui, ticket, FILE, root.name, WEEKDAY["cron"], MONDAY["cron"], "inbox",
                         NEW["id"], "+1 ~1 -1 triggers", "No tasks run", "No listener starts",
                         touch=touch)
            assert all('"ticket":42' not in page and "Reviewareport" not in page for page in pages)
            confirm(ui, touch)
            read(ui, ticket, touch=touch)
            if touch:
                ui.tap("Back", last=True)
            else:
                ui.send(ESC)
            assert "Edit proposal" in ui.screen.display[0], ui.text()
            assert saved_ticket.read_bytes() == pending
            confirm(ui, touch)
            target = ui.find("Grant", last=True)
            ui.send(b"\x1b[200~y\x1b[201~")
            cancel_drag(ui, target)
            ui.pointer(*target)
            ui.resize(cols + 1, rows)
            ui.frame()
            ui.pointer(*target, "up")
            ui.resize(cols, rows)
            ui.frame()
            assert saved_ticket.read_bytes() == pending
            apply(client, ticket, error=True, code="approval_required")
            assert "Edit proposal" in ui.screen.display[0] and "Grant" not in ui.screen.display[-2]
            confirm(ui, touch)
            submit(ui, touch)
            assert path.read_bytes() == HERE
            result = apply(client, ticket)
            assert result["applied"] and result["diff"] == proposal["diff"]
            saved = path.read_bytes()
            assert hashlib.sha256(saved).hexdigest() == proposal["result"]
            assert json.loads(saved) == {**graph, "triggers": [MONDAY, NEW]}
            assert not saved_ticket.exists()
            apply(client, ticket, error=True)
            canvas(ui)
            ui.send(b"s")
            ui.find("conflict")
            assert path.read_bytes() == saved
            ui.send(b"o")
            ui.find("Reloaded")
            ui.send(b"T")
            choose(ui, NEW["id"])
            ui.find(NEW["id"])
            canvas(ui)
    assert not (root / "state" / "weave.sqlite3").exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve(strict=True)
    for screen in (Screen, Graphics):
        for cols, rows in ((22, 9), (38, 20), (124, 35)):
            with tempfile.TemporaryDirectory(prefix="weave-new-報告-") as tmp:
                create(weave, Path(tmp).resolve(), screen, cols, rows)
            print(f"PASS {screen.__name__} {cols}×{rows} create from a blank board")
            with tempfile.TemporaryDirectory(prefix="weave-報告-") as tmp:
                exercise(weave, Path(tmp).resolve(), screen, cols, rows)
            print(f"PASS {screen.__name__} {cols}×{rows} local approval and reload")
