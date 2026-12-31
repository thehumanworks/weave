"""An interactive foreground listener asks the controlling terminal only.

The independent client gives the listener a fresh foreground PTY and three
separate pipes. A cancelled or stale prompt must leave every bearer byte
unread and no state behind. Only a matching answer may admit one local POST.
"""

import argparse
import errno
import fcntl
import json
import os
import pty
import re
import select
import struct
import subprocess
import tempfile
import termios
import tty
from contextlib import contextmanager
from pathlib import Path
from time import monotonic

import pyte
import trigger_receipts as hooks
import trigger_start as start

PROMPT = re.compile(rb"Type ([0-9]{6}) to arm\r?\n> $")
INPUT = (hooks.TOKEN + "\n").encode()
KEY = "weave-confirm-73"


@contextmanager
def terminal(cwd, args, size, case):
    master, slave = pty.openpty()
    rd, wr = os.pipe()
    cols, rows = size
    with os.fdopen(master, "rb", buffering=0) as screen, os.fdopen(rd, "rb") as pipe:
        with os.fdopen(wr, "wb") as writer:
            writer.write(INPUT)
        with os.fdopen(slave, "rb") as device:
            fcntl.ioctl(device, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
            if case == "noncanonical":
                tty.setraw(slave)
            if case in ("no-onlcr", "no-opost"):
                settings = termios.tcgetattr(slave)
                settings[1] &= ~(termios.OPOST if case == "no-opost" else termios.ONLCR)
                termios.tcsetattr(slave, termios.TCSANOW, settings)

            def attach():
                os.setsid()
                if case != "detached":
                    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

            child = subprocess.Popen(
                [start.WEAVE, *args, "--confirm", "--json"],
                cwd=cwd, env=start.env(cwd), stdin=pipe,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0,
                preexec_fn=attach, pass_fds=(slave,),
            )
        try:
            yield child, screen, pipe
        finally:
            if child.poll() is None:
                child.kill()
            screen.close()
            child.wait(timeout=5)
            child.stdout.close()
            child.stderr.close()


def read_terminal(screen, *, prompt=False):
    # Darwin may wait at exit for the PTY master to drain echoed bytes.
    deadline = monotonic() + 6
    data = b""
    while len(data) < 65536:
        assert select.select([screen], [], [], max(0, deadline - monotonic()))[0], "stuck prompt"
        try:
            chunk = screen.read(4096)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            chunk = b""
        if not chunk:
            assert not prompt, "listener exited without asking the controlling terminal"
            return data
        data = start.private(data + chunk)
        if prompt and PROMPT.search(data):
            return data
    raise AssertionError("unbounded terminal output")


def review(screen, pipe, child, cwd, plan, size):
    data = read_terminal(screen, prompt=True)
    code = PROMPT.search(data)[1]
    for key in ("source", "workspace", "state", "snapshot", "approval"):
        assert plan[key].encode() in data, key
    viewport = pyte.Screen(*size)
    pyte.ByteStream(viewport).feed(data)
    text = "\n".join(viewport.display)
    row = viewport.cursor.y
    assert viewport.display[row - 1].rstrip() == f"Type {code.decode()} to arm"
    assert viewport.display[row].rstrip() == ">" and viewport.cursor.x == 2
    trigger = plan["trigger"]
    timing = "POST " + plan["route"] if "route" in plan else plan["next_utc"][0]
    for word in (trigger["id"], trigger["kind"], start.SOURCE, timing,
                 "1 run", "4 jobs", "300", "event"):
        assert word in text, (size, word, text)
    assert not select.select([child.stdout], [], [], 0)[0], "output before confirmation"
    count, = struct.unpack("i", fcntl.ioctl(pipe, termios.FIONREAD, bytes(4)))
    assert count == len(INPUT), "listener read stdin before consent"
    assert not (cwd.parent / "state").exists() and not (cwd / start.OUTPUT).exists()
    return code


def answer(case, code):
    wrong = b"000000" if code != b"000000" else b"999999"
    return {
        "wrong": wrong + b"\n",
        "extra": code + b"x\n",
        "empty": b"\n",
        "no-onlcr": b"\n",
        "no-opost": b"\n",
        "eof": b"\x04",
        "partial": code + b"\x04\x04",
        "interrupt": b"\x03",
    }.get(case, code + b"\n")


def post(ready, status):
    address = re.fullmatch(r"http://127\.0\.0\.1:([0-9]+)/hooks/inbox", ready["url"])
    assert address and 0 < int(address[1]) <= 65535
    return hooks.post((int(address[1]), "/hooks/inbox"), KEY, status)


def receipt(cwd, run_id, events, launch):
    assert [e["event"] for e in events] == ["accepted", "finished", "stopped"]
    assert events[0]["run_id"] == events[1]["run_id"] == run_id
    assert events[-1]["reason"] == "limit" and events[-1]["admitted"] == 1
    event = {"kind": "webhook", "trigger": "inbox", "delivery_id": KEY, "body": hooks.BODY}
    first = (cwd / start.OUTPUT).rename(cwd / "first.json")
    assert json.loads(start.private(first.read_bytes())) == event
    # A restart using the reviewed digest must find the original receipt.
    with start.foreground(cwd, launch, webhook=True) as (owner, ready):
        assert post(ready, 200) == run_id
        owner.terminate()
        start.stopped(owner, "signal", 130)
    assert not (cwd / start.OUTPUT).exists(), "duplicate delivery wrote another file"
    assert [r["run_id"] for r in start.cli(cwd, "runs")] == [run_id]
    saved = start.cli(cwd, "show", run_id)
    assert saved["status"] == "succeeded"
    assert json.loads(saved["nodes"]["event"]["output"]) == event


def exercise(cwd, size, case):
    dates = start.fixture(cwd)
    source = cwd / start.SOURCE
    expected = source.read_bytes()
    trigger = "weekday" if case == "weekday" else "inbox"
    args = ("listen", start.SOURCE, trigger, "--max-runs", "1")
    plan = start.cli(cwd, *args)
    if case == "conflict":
        args += ("--approve", plan["approval"])
    with terminal(cwd, args, size, case) as (child, screen, pipe):
        can_prompt = case not in ("detached", "noncanonical", "conflict")
        code = None
        if can_prompt:
            code = review(screen, pipe, child, cwd, plan, size)
            if case == "stale":
                expected += b"\n"
                source.write_bytes(expected)
            elif case == "symlink":
                source.rename(cwd / "copy.json")
                source.symlink_to("copy.json")
            os.write(screen.fileno(), answer(case, code))

        if case in ("inbox", "weekday"):
            ready = start.ready_event(child)
            assert ready["event"] == "ready" and ready["trigger"] == trigger
            assert not (cwd / start.OUTPUT).exists()
            if case == "weekday":
                assert ready["next_utc"] == dates
                os.write(screen.fileno(), b"\x03")
            else:
                run_id = post(ready, 202)

        trailing = read_terminal(screen)
        assert can_prompt or not PROMPT.search(trailing)
        out, err = child.communicate(timeout=5)
        start.private(out + err)
        events = [json.loads(line) for line in out.splitlines()]
        unread = pipe.read()
        assert unread == (b"" if case == "inbox" else INPUT), "unexpected stdin consumption"
        assert source.read_bytes() == expected
        assert source.is_symlink() == (case == "symlink")
        if case == "inbox":
            assert child.returncode == 0
            receipt(cwd, run_id, events, start.Launch(args, plan["approval"]))
            return
        assert not (cwd / start.OUTPUT).exists()
        if case == "weekday":
            assert child.returncode == 130
            assert events == [{"event": "stopped", "reason": "signal", "admitted": 0}]
            assert start.cli(cwd, "runs") == []
            return
        assert child.returncode == (130 if case == "interrupt" else 2), (case, child.returncode)
        if case not in ("conflict", "interrupt"):
            assert len(events) == 1 and events[0].get("error"), case
        else:
            assert all(e.get("error") for e in events)
        assert not (cwd.parent / "state").exists(), case
        return code


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    start.WEAVE = parser.parse_args().weave.resolve(strict=True)
    start.TOKEN = hooks.TOKEN
    for size in ((22, 9), (38, 20), (124, 35)):
        cases = ["inbox", "weekday"]
        if size == (22, 9):
            cases.extend(("no-onlcr", "no-opost"))
            cases += ["conflict", "detached", "noncanonical", "wrong", "extra",
                      "empty", "eof", "partial", "interrupt", "stale", "symlink"]
        for case in cases:
            with tempfile.TemporaryDirectory(prefix="weave-confirm-") as folder:
                cwd = Path(folder).resolve() / "work"
                cwd.mkdir()
                if case == "empty":
                    # Reopen an identical plan. A fixed challenge must fail,
                    # but two independent six-digit codes can coincide.
                    codes = {exercise(cwd, size, case) for _ in range(4)}
                    assert len(codes) > 1, "listener reused a fixed confirmation code"
                else:
                    exercise(cwd, size, case)
        print(f"PASS {size[0]}×{size[1]} foreground confirmation ({len(cases)} cases)")


if __name__ == "__main__":
    main()
