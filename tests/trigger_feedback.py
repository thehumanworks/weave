"""Distinguish a webhook retry, conflict and busy source from a fresh launch.

Count authenticated admission decisions only. The foreground terminal must
not hold the sender's HTTP reply or change its shell's descriptor flags.
"""

import argparse
import fcntl
import http.client
import json
import os
import pty
import re
import select
import sqlite3
import struct
import subprocess
import termios
from contextlib import ExitStack, closing, contextmanager
from pathlib import Path
from time import monotonic

import pyte

import trigger_receipts as h


KEY = "private-feedback-key"


def public(raw):
    h.private(raw)
    for value in (KEY, "private receipt", "private-other", "WEAVE_RUN_ID", str(Path.cwd())):
        assert value.encode() not in raw, "listener feedback included private data"
    return raw


def rejected(address):
    h.post(address, KEY, 400, [])
    port, route = address
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        client.request("POST", route, b"{}", {
            "Content-Type": "application/json", "Idempotency-Key": KEY,
        })
        assert h.reply(client) == (401, None)


def traffic(address, run):
    rejected(address)
    assert h.post(address, KEY, 200) == run
    h.post(address, KEY, 409, {"title": "private-other"})
    h.post(address, KEY + "-busy", 429)


def stop(owner):
    owner.terminate()
    assert owner.wait(timeout=5) == 130
    assert not public(owner.stderr.read())


def machine():
    with h.workspace() as gate:
        with h.listener() as (owner, address):
            rejected(address)
            stop(owner)
            assert json.loads(public(owner.stdout.read())) == {
                "event": "stopped", "admitted": 0, "reason": "signal",
            }

        with h.listener() as (owner, address):
            run = h.post(address, KEY, 202)
            with h.worker(gate, KEY, run):
                traffic(address, run)
            h.finished(run)
            stop(owner)
            events = [json.loads(line) for line in public(owner.stdout.read()).splitlines()]
            assert [e["event"] for e in events] == ["accepted", "finished", "stopped"]
            assert events[0]["run_id"] == events[1]["run_id"] == run
            assert events[1]["status"] == "succeeded"
            assert events[-1] == {
                "event": "stopped", "admitted": 1, "reason": "signal",
                "webhook": {"duplicate": 1, "conflict": 1, "busy": 1, "receipt_limit": 0},
            }, events[-1]

        # Fill this disposable journal to the receipt cap without launching
        # any more tasks. A known retry still returns its original ID to the
        # sender. That ID must not appear on a second listener's stdout.
        with closing(sqlite3.connect(h.DB)) as db:
            source, body = db.execute("SELECT source, body FROM trigger_receipts").fetchone()
            db.execute("""
                WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<99999)
                INSERT INTO trigger_receipts(key, source, body, run_id)
                SELECT CAST(printf('%032x', i) AS BLOB), ?, ?, printf('%016x', i) FROM ids
            """, (source, body))
            db.commit()
        with h.listener() as (owner, address):
            for _ in range(3):
                assert h.post(address, KEY, 200) == run
            h.post(address, KEY + "-extra", 503)
            stop(owner)
            raw = public(owner.stdout.read())
            assert run.encode() not in raw
            assert json.loads(raw) == {
                "event": "stopped", "admitted": 0, "reason": "signal",
                "webhook": {"duplicate": 3, "conflict": 0, "busy": 0, "receipt_limit": 1},
            }
        assert [item[0] for item in h.launches()] == [run]


def read_until(master, *markers):
    deadline = monotonic() + 4
    data = bytearray()
    while not all(marker in data for marker in markers):
        wait = deadline - monotonic()
        assert wait > 0 and select.select([master], [], [], wait)[0], ("missing feedback", markers)
        block = os.read(master, 32768)
        assert block and len(data) < 65536
        data.extend(block)
    return public(bytes(data))


@contextmanager
def terminal(cols, rows, *, raw_lines=False, merged=False, machine=False):
    args = ("listen", h.FILE, "inbox", *h.OPTIONS)
    token = h.cli(*args)["approval"]
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        if raw_lines:
            settings = termios.tcgetattr(slave)
            settings[1] &= ~termios.OPOST
            termios.tcsetattr(slave, termios.TCSANOW, settings)
        # Darwin's first write itself changes F_GETFL. Prime it first.
        os.write(slave, b".")
        assert os.read(master, 1) == b"."
        flags = fcntl.fcntl(slave, fcntl.F_GETFL)
        extra = ["--json"] if machine else []
        owner = subprocess.Popen([h.WEAVE, *args, "--approve", token, *extra], env=h.env(),
                                 stdout=slave, stderr=slave if merged else subprocess.PIPE,
                                 stdin=subprocess.PIPE)
        try:
            owner.stdin.write((h.TOKEN + "\n").encode())
            owner.stdin.close()
            ready = read_until(master, b"/hooks/inbox")
            port = re.search(rb"127\.0\.0\.1:(\d+)/hooks/inbox", ready)
            assert port and fcntl.fcntl(slave, fcntl.F_GETFL) == flags
            yield owner, (int(port[1]), "/hooks/inbox"), master, slave
            assert fcntl.fcntl(slave, fcntl.F_GETFL) == flags
        finally:
            if owner.poll() is None:
                owner.terminate()
                try:
                    owner.wait(timeout=6)
                except subprocess.TimeoutExpired:
                    owner.kill()
                    owner.wait(timeout=5)
            if owner.stderr:
                owner.stderr.close()
    finally:
        os.close(master)
        os.close(slave)


def visible(cols, rows, **options):
    screen = pyte.Screen(cols, rows)
    stream = pyte.ByteStream(screen)
    with h.workspace() as gate, terminal(cols, rows, **options) as (owner, address, master, _):
        run = h.post(address, KEY, 202)
        with h.worker(gate, KEY, run):
            stream.feed(read_until(master, run.encode()))
            assert any(f"Run {run}" in line for line in screen.display), "split run ID"
            started = monotonic()
            traffic(address, run)
            for _ in range(3):
                assert h.post(address, KEY, 200) == run
            totals = ("200 duplicate ×4", "409 key conflict ×1", "429 busy ×1")
            feedback = read_until(master, *(notice.encode() for notice in totals))
            # Under a burst, print at most one batch per second. Allow the
            # first notice to go out immediately and the next to coalesce.
            assert feedback.count(b"200 duplicate") <= 1 + int(monotonic() - started)
            assert run.encode() not in feedback, "duplicate echoed a run ID"
            assert not re.search(rb"\b40[01]\b", feedback)
            stream.feed(feedback)
            for notice in totals:
                assert any(notice in line for line in screen.display), notice
        h.finished(run)
        lookup = ("Run " if cols == 22 else "weave show ") + run
        stream.feed(read_until(master, b"succeeded", lookup.encode()))
        assert any("succeeded" in line for line in screen.display)
        assert any(lookup in line for line in screen.display), "wrapped run lookup"
        stop(owner)
        read_until(master, b"Stopped")
        assert [item[0] for item in h.launches()] == [run]


def hangup(active):
    # An inherited PTY need not send SIGHUP when its reader disappears.
    # Close its last master without changing descriptor numbers for cleanup.
    with h.workspace() as gate, terminal(22, 9) as (owner, address, master, _):
        if active:
            run = h.post(address, KEY, 202)
            child, _ = gate.accept()
        try:
            with open(os.devnull, "rb") as sink:
                os.dup2(sink.fileno(), master)
            assert owner.wait(timeout=5) == 2
            if active:
                child.settimeout(2)
                assert child.recv(1) == b""
                assert h.cli("show", run)["status"] == "cancelled"
            else:
                assert not h.launches()
            assert not Path("effect").exists()
        finally:
            if active:
                child.close()


def lost_during_admission():
    with h.workspace(), h.listener() as (owner, address), ExitStack() as stack:
        with h.hold_writer():
            client = stack.enter_context(h.request(address, KEY))
            h.wait_for_claims(1)
            owner.stdout.close()
            owner.stdout = None
        assert h.reply(client) == (503, None)
        assert owner.wait(timeout=5) == 2
        assert not h.launches() and not h.cli("runs")


def stalled(shutdown=False, machine=False):
    with h.workspace() as gate, terminal(22, 9, merged=shutdown, machine=machine) as port:
        owner, address, master, slave = port
        # A separate open file description lets us fill the PTY without
        # accidentally enabling nonblocking mode on the listener itself.
        writer = os.open(os.ttyname(slave), os.O_WRONLY | os.O_NOCTTY | os.O_NONBLOCK)
        try:
            count = 0
            for size in (2048, 1):
                while count < 1024 * 1024:
                    try:
                        count += os.write(writer, b"x" * size)
                    except BlockingIOError:
                        break
            assert 0 < count < 1024 * 1024 and os.get_blocking(slave)
            if shutdown:
                owner.terminate()
                assert owner.wait(timeout=8) == 2
                assert not h.launches()
                return
            with h.request(address, KEY) as client, h.worker(gate, KEY) as run:
                replied = bool(select.select([client.sock], [], [], 1.5)[0])
                assert os.get_blocking(slave)
                if replied:
                    assert h.reply(client) == (202, run)
                    assert h.post(address, KEY, 200) == run, "admission stopped while PTY was full"
            h.finished(run)
        finally:
            os.close(writer)
            while select.select([master], [], [], 0)[0]:
                public(os.read(master, 32768))
        assert replied, "full PTY held the HTTP reply after a committed launch"
        assert [item[0] for item in h.launches()] == [run]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    h.WEAVE = parser.parse_args().weave.resolve(strict=True)
    machine()
    print("PASS authenticated webhook totals and receipt limit at shutdown")
    for size in ((22, 9), (38, 20), (124, 35)):
        visible(*size)
        print(f"PASS {size[0]}×{size[1]} foreground webhook feedback")
    visible(22, 9, raw_lines=True)
    print("PASS foreground lines without terminal newline processing")
    stalled()
    print("PASS webhook HTTP reply and worker completion with a full PTY")
    for json_mode in (False, True):
        stalled(shutdown=True, machine=json_mode)
    print("PASS shutdown deadline with stdout and stderr on the same full PTY")
    for active in (False, True):
        hangup(active)
    lost_during_admission()
    print("PASS a lost foreground reader disarms the listener and cancels active work")
