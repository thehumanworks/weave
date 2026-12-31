"""An operator's confirmation belongs to a single immutable review."""

import argparse
import fcntl
import hashlib
import json
import os
import select
from pathlib import Path
import tempfile

from acceptance import Screen
from approval_ui import FILE, HERE, canvas, cli, client_for, confirm, detail, editor, propose
from graphics import Graphics
from mcp_edit import apply, call
from mcp_stdio import StdioClient, isolated_env


def create_through_alias(weave, root):
    alias = root / "alias"
    foreign = root / "other"
    foreign.mkdir()
    alias.symlink_to(root, target_is_directory=True)
    path = root / FILE
    with StdioClient(weave, root) as client:
        client.discover()
        draft = call(client, "weave_create", {"file": FILE, "document": HERE.decode()})
        ticket = draft["proposal"]
        stored = root / "state/mcp-approvals" / ticket
        pending = stored.read_bytes()
        argv = [weave, "edit", "--text", "--mobile", alias / FILE]
        with Screen(argv, root, isolated_env(root), 38, 20) as ui:
            def review():
                ui.send(b"P")
                ui.find(ticket[:8])
                ui.send(b"\r")
                ui.find("Create proposal")
                ui.send(b"a")
                ui.find("Allow new file?")

            review()
            # Both names are absent. The directory is the only difference.
            alias.unlink()
            alias.symlink_to(foreign, target_is_directory=True)
            ui.send(b"y")
            ui.find("Check ticket")
            assert stored.read_bytes() == pending, ui.text()
            apply(client, ticket, error=True, code="approval_required")
            assert not path.exists() and not (foreign / FILE).exists()
            alias.unlink()
            alias.symlink_to(root, target_is_directory=True)
            ui.send(b"y")
            assert stored.read_bytes() == pending, ui.text()
            review()
            ui.send(b"y")
            ui.find("Allowed once")
            assert not path.exists()
            apply(client, ticket)
            assert hashlib.sha256(path.read_bytes()).hexdigest() == draft["result"]
            assert not (foreign / FILE).exists()
            canvas(ui)


def result_after_broken_refresh(ui, client, store):
    ticket = propose(client)["proposal"]
    for revoke in (False, True):
        detail(ui, ticket, False)
        confirm(ui, False, revoke=revoke)
        # A second private file can fail verification on the next listing.
        # The outcome for the reviewed ticket must remain visible.
        broken = store / propose(client)["proposal"]
        broken.write_bytes(broken.read_bytes() + b"\n")
        try:
            ui.send(b"y")
            if revoke:
                assert not (store / ticket).exists()
                ui.find("Revoked")
            else:
                assert json.loads((store / ticket).read_bytes().splitlines()[0])["approved"]
                ui.find("Allowed once")
        finally:
            broken.unlink()
        canvas(ui)


def renamed(ui, client, store, path, weave, root):
    ticket = propose(client)["proposal"]
    pending = (store / ticket).read_bytes()
    other = path.with_name(FILE.upper())
    detail(ui, ticket, False)
    confirm(ui, False)
    path.rename(other)
    try:
        ui.send(b"y")
        assert (store / ticket).read_bytes() == pending, ui.text()
    finally:
        other.rename(path)
    canvas(ui)
    cli(weave, root, "approve", ticket, "--yes")
    path.rename(other)
    try:
        apply(client, ticket, error=True, code="file_unavailable")
        assert other.read_bytes() == HERE
    finally:
        other.rename(path)
    cli(weave, root, "approve", ticket, "--revoke")


def stale_wait(ui, store, ticket, path, pending):
    detail(ui, ticket, False)
    confirm(ui, False)
    guard = os.open(store, os.O_RDONLY)
    try:
        fcntl.flock(guard, fcntl.LOCK_EX)
        os.write(ui.master, b"y")
        # The earlier implementation checked the file before waiting here.
        assert not select.select([ui.master], [], [], 0.2)[0]
        path.write_bytes(HERE + b"\n")
    finally:
        os.close(guard)
    ui.frame()
    assert (store / ticket).read_bytes() == pending, ui.text()
    assert path.read_bytes() == HERE + b"\n"
    path.write_bytes(HERE)
    canvas(ui)


def resized(ui, store, ticket, cols, rows, pending):
    for action in ("Allow", "Revoke"):
        detail(ui, ticket, False)
        x, y = ui.find(action, last=True)
        tap = (x + 2, y)
        ui.tap(tap)
        assert "?" in ui.screen.display[0], ui.text()
        # Two complete gestures. The old confirmation shifted under this finger.
        ui.resize({22: 38 if action == "Allow" else 44, 38: 76, 124: 196}[cols], rows)
        ui.frame()
        ui.tap(tap)
        assert (store / ticket).read_bytes() == pending, ui.text()
        assert "Edit proposal" in ui.screen.display[0], ui.text()
        ui.resize(cols, rows)
        ui.frame()
        confirm(ui, False)
        ui.resize(20, 8)
        ui.frame()
        ui.send(b"\x1b")
        ui.resize(cols, rows)
        ui.frame()
        ui.send(b"y")
        assert (store / ticket).read_bytes() == pending, ui.text()
        assert "Edit proposal" in ui.screen.display[0], ui.text()
        canvas(ui)


def race(weave, root, screen, cols, rows):
    path = root / FILE
    path.write_bytes(HERE)
    (root / "bin").mkdir()
    store = root / "state/mcp-approvals"
    with client_for(weave, root, filename=FILE) as client:
        client.discover()
        ticket = propose(client)["proposal"]
        pending = (store / ticket).read_bytes()
        with editor(weave, root, screen, cols, rows) as ui:
            stale_wait(ui, store, ticket, path, pending)
            resized(ui, store, ticket, cols, rows, pending)
            detail(ui, ticket, False)
            confirm(ui, False)
            # A failed refresh must disarm the previous question before
            # looking at the store. Recovering read access must not revive it.
            malformed = store / ("f" * 32)
            with malformed.open("xb") as dummy:
                dummy.write(b"invalid\n")
            malformed.chmod(0o600)
            try:
                ui.send(b"P")
            finally:
                malformed.unlink()
            ui.send(b"y")
            assert (store / ticket).read_bytes() == pending, ui.text()
            assert "Grant" not in ui.screen.display[-2], ui.text()
            canvas(ui)

            # The other terminal approved after this pending withdrawal
            # was reviewed. Its changed state must survive the old answer.
            detail(ui, ticket, False)
            confirm(ui, False, revoke=True)
            cli(weave, root, "approve", ticket, "--yes")
            approved = (store / ticket).read_bytes()
            assert json.loads(approved.splitlines()[0])["approved"] is True
            ui.send(b"y")
            assert (store / ticket).read_bytes() == approved, ui.text()
            canvas(ui)
            detail(ui, ticket, False)
            assert "Allow" not in ui.screen.display[-2], ui.text()
            confirm(ui, False, revoke=True)
            ui.send(b"y")
            assert not (store / ticket).exists()
            ui.send(b"P")
            assert "1/1" not in ui.text() and "none" in ui.screen.display[0], ui.text()
            canvas(ui)
            result_after_broken_refresh(ui, client, store)
            renamed(ui, client, store, path, weave, root)
        assert path.read_bytes() == HERE
        assert not (root / "state/weave.sqlite3").exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    exe = parser.parse_args().weave.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="weave-alias-") as directory:
        create_through_alias(exe, Path(directory).resolve())
    print("PASS creation review rechecks the editor's directory alias before granting")
    for screen, cols, rows in ((Screen, 22, 9), (Graphics, 38, 20), (Screen, 124, 35)):
        with tempfile.TemporaryDirectory(prefix="weave-review-") as directory:
            race(exe, Path(directory).resolve(), screen, cols, rows)
    print("PASS failed approval refresh and simultaneous operator grant")
