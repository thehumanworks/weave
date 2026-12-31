"""Run an approved MCP edit while a real foreground listener owns this file.

An edit during writer contention cannot start a stale delivery. A committed
worker keeps its snapshot, and an already approved edit cannot be replayed,
including after the old bytes are restored.
"""
import argparse
from contextlib import ExitStack
import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import termios

import pyte

import trigger_receipts as h
from mcp_edit import apply, call, cli, client_for, worksheet


def propose(client):
    old = worksheet(client)
    change = {"id": "inbox", "kind": "webhook"}  # clear the mapped event
    result = call(client, "weave_propose", {"base": old["base"], "update_triggers": [change]})
    assert result["diff"]["updated_triggers"] == [{"before": old["triggers"][0], "after": change}]
    ticket = result["proposal"]
    cli(h.WEAVE, Path.cwd(), "approve", ticket, "--yes")
    return ticket


def selection_changed(owner):
    assert owner.wait(timeout=3) == 2
    event = json.loads(h.private(owner.stdout.readlines()[-1]))
    assert (event["event"], event["reason"]) == ("stopped", "changed")


def preview(ticket, cols, rows):
    # Let the real command measure stdout as it would over SSH.
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        raw = bytearray()
        with subprocess.Popen([h.WEAVE, "approve", ticket], env=h.env(), stdin=subprocess.DEVNULL,
                              stdout=slave, stderr=slave) as command:
            assert command.wait(timeout=5) == 0
            while select.select([master], [], [], 0)[0]:
                try:
                    data = os.read(master, 4096)
                except OSError as exc:
                    if exc.errno != errno.EIO:
                        raise
                    break
                if not data:
                    break
                raw.extend(data)
        screen = pyte.Screen(cols, rows)
        pyte.ByteStream(screen).feed(bytes(raw))
        return "\n".join(screen.display)
    finally:
        os.close(master)
        os.close(slave)


def review():
    with h.workspace(), client_for(h.WEAVE, Path.cwd(), filename=str(h.FILE)) as client:
        client.discover()
        base = worksheet(client)["base"]
        original = h.FILE.read_bytes()
        ticket = call(client, "weave_propose", {
            "base": base, "update_triggers": [{"kind": "webhook", "id": "inbox"}],
            "remove_triggers": ["audit"],
            "add_triggers": [{"kind": "schedule", "id": "weekday", "cron": "15 7 * * 1-5", "input": "event"}],
        })["proposal"]
        for cols, rows in [(22, 9), (38, 20), (124, 35)]:
            body = preview(ticket, cols, rows)
            for label in ("+1 ~1 -1 triggers", "No listener starts.", "No tasks run.", "Review only"):
                assert label in body, body
            if cols > 22:
                for label in ("- audit", "- inbox → event", "+ inbox · samples", "+ weekday", "15 7 * * 1-5"):
                    assert label in body, body
        apply(client, ticket, error=True)
        # Even an ordinary card edit stops an armed file when observed.
        card = {"id": "extra", "task": {"kind": "json_input", "value": {}}}
        ticket = call(client, "weave_propose", {"base": base, "add_nodes": [card]})["proposal"]
        assert "intake" in cli(h.WEAVE, Path.cwd(), "approve", ticket)
        assert h.FILE.read_bytes() == original and not h.DB.exists()


def check_restore():
    # Rejected before consume: the same grant can still authorize its
    # original exact snapshot. A reply lost after consume cannot do so.
    with h.workspace(), client_for(h.WEAVE, Path.cwd(), filename=str(h.FILE)) as client:
        client.discover()
        before = h.FILE.read_bytes()
        ticket = propose(client)
        h.FILE.write_bytes(before + b"\n")
        apply(client, ticket, error=True, code="stale_base")
        h.FILE.write_bytes(before)
        apply(client, ticket)
        assert "input" not in worksheet(client)["triggers"][0]
        h.FILE.write_bytes(before)
        apply(client, ticket, error=True)
        assert h.FILE.read_bytes() == before and not h.DB.exists()


def check(committed):
    with h.workspace() as gate, client_for(h.WEAVE, Path.cwd(), filename=str(h.FILE)) as client:
        client.discover()
        original = h.FILE.read_bytes()
        selected = json.loads(original)["triggers"][0]
        with h.listener() as (owner, url):
            ticket = propose(client)
            assert h.FILE.read_bytes() == original and owner.poll() is None
            if committed:
                run = h.post(url, "once", 202)
                with h.worker(gate, "once", run):
                    apply(client, ticket)
                    assert "input" not in worksheet(client)["triggers"][0]
                    assert h.cli("show", run, "--workflow")["triggers"][0] == selected
                    assert owner.poll() is None
                h.finished(run)
                selection_changed(owner)
                assert len(h.launches()) == 1
            else:
                with ExitStack() as stack:
                    with h.hold_writer():
                        connection = stack.enter_context(h.request(url, "once"))
                        h.wait_for_claims(1)
                        apply(client, ticket)
                        assert "input" not in worksheet(client)["triggers"][0]
                        # Let admission acquire SQLite after the new bytes are visible.
                    h.refused(connection, {503})
                selection_changed(owner)
                assert h.cli("runs") == [] and not h.launches()
        h.FILE.write_bytes(original)
        apply(client, ticket, error=True)
        assert h.FILE.read_bytes() == original
        with h.listener() as (_, url):
            if committed:
                assert h.post(url, "once", 200) == run
            else:
                with h.worker(gate, "once", h.post(url, "once", 202)) as run:
                    pass
                h.finished(run)
        assert [recorded for recorded, _ in h.launches()] == [run]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    h.WEAVE = parser.parse_args().weave.resolve(strict=True)
    review()
    check_restore()
    for committed in (False, True):
        check(committed)
    print("PASS concurrent MCP edits before and after trigger admission")
