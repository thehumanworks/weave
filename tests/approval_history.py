"""An operator's pending retry must follow the actual retained values.

Build two real histories at the same revision. A review of branch A must
not be able to authorize branch B, even with identical step statuses. A
fresh approval on B runs only the failed branch with the B input once.
"""

import argparse
import json
from pathlib import Path
import tempfile

from acceptance import Screen
from approval_ui import canvas, confirm, submit
from graphics import Graphics
from mcp_admission import restore_journal
from mcp_operations import PHONE, RECOVERY, cli, client_for, execute, prepare, tool
from recovery_evidence import branches


def preview(client, saved):
    plan = tool(client, RECOVERY, {
        "run_id": saved["run_id"], "revision": saved["revision"], "action": "retry", "from": "act",
    })
    assert plan["kept"] == ["read"] and plan["execute"] == ["act", "out"]
    assert "choice" not in json.dumps(plan)
    return plan["proposal"]


def open_retry(ui, ticket, touch, saved):
    canvas(ui)
    ui.send(b"P")
    assert ticket[:8] in ui.text() and "Retry" in ui.text(), ui.text()
    assert saved["run_id"][:8] in ui.text(), ui.text()
    if touch:
        ui.tap("Retry")
    else:
        ui.send(b"\r")
    assert "Retry proposal" in ui.screen.display[0], ui.text()


def exercise(weave, root, screen, cols, rows):
    cwd, state, other, saved = branches(weave, root, undo=False)
    _, env = prepare(cwd, state)
    touch = screen is Graphics
    flags = [] if touch else ["--text"]
    if cols < 124:
        flags.append("--mobile")
    with client_for(weave, cwd, state, history=True, run=True) as client:
        client.discover()
        ticket = preview(client, saved)
        record = state / "mcp-approvals" / ticket
        pending = record.read_bytes()
        with screen([weave, "edit", *flags, PHONE], cwd, env, cols, rows) as ui:
            open_retry(ui, ticket, touch, saved)
            confirm(ui, touch, action="retry")
            # Both clients are idle with no active writer or read transaction.
            restore_journal(other, state)
            if touch:
                ui.tap("Grant", last=True)
            else:
                ui.send(b"y")
            assert record.read_bytes() == pending, ui.text()
            ui.find("Check ticket")
            open_retry(ui, ticket, touch, saved)
            assert "Allow" not in ui.screen.display[-2], ui.text()
            confirm(ui, touch, revoke=True)
            submit(ui, touch, revoke=True)
            assert not record.exists()

            fresh = preview(client, saved)
            open_retry(ui, fresh, touch, saved)
            confirm(ui, touch, action="retry")
            submit(ui, touch)
            assert not (cwd / "calls").exists()
            final = execute(client, fresh)
            assert final["status"] == "succeeded" and "choice" not in json.dumps(final)
            execute(client, fresh, failed=True)
            assert (cwd / "calls").read_text() == "act\n"
            assert (cwd / "received").read_bytes() == b"choiceB"
            current = cli(weave, cwd, state, "show", saved["run_id"], "--json", structured=True)
            assert current["revision"] == final["revision"] > saved["revision"]
            assert current["nodes"]["read"]["output"] == "choiceB"
            assert current["nodes"]["out"]["status"] == "succeeded"
            canvas(ui)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve(strict=True)
    for screen, cols, rows in ((Screen, 22, 9), (Graphics, 38, 20), (Screen, 124, 35)):
        with tempfile.TemporaryDirectory() as folder:
            exercise(weave, Path(folder).resolve(), screen, cols, rows)
    print("PASS reviewed retry refuses restored evidence and runs the retained input once")


if __name__ == "__main__":
    main()
