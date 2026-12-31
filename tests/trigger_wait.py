"""Refuse queued answers and observe changes while a bearer line is in flight.

A correct answer may release only the first half of a webhook bearer. During
the remaining wait an edit, lost terminal, change of line mode or Ctrl+C must
prevent readiness and journal creation. An unchanged control must reach ready.
"""

import argparse
import fcntl
import json
import os
import pty
import select
import signal
import struct
import subprocess
import tempfile
import termios
import tty
from contextlib import ExitStack
from pathlib import Path
from time import monotonic, sleep

import trigger_confirm as confirm
import trigger_start as start


def queued(fd):
    return struct.unpack("i", fcntl.ioctl(fd, termios.FIONREAD, bytes(4)))[0]


def wait_for(condition):
    until = monotonic() + 5
    while not condition():
        assert monotonic() < until, "did not reach the expected input boundary"
        sleep(0.005)


def extra_line(child, screen, device, answer):
    # Prevent the child from seeing just the first line during delivery.
    child.send_signal(signal.SIGSTOP)
    try:
        wait_for(lambda: os.waitpid(child.pid, os.WNOHANG | os.WUNTRACED)[0] != 0)
        lines = answer + b"extra\n"
        os.write(screen.fileno(), lines)
        wait_for(lambda: queued(device) == len(lines))
    finally:
        child.send_signal(signal.SIGCONT)


def exercise(cwd, case):
    start.fixture(cwd)
    source = cwd / start.SOURCE
    expected = source.read_bytes()
    state = cwd.parent / "state"
    prefix, suffix = confirm.INPUT[:12], confirm.INPUT[12:]
    with ExitStack() as stack:
        master, slave = pty.openpty()
        rd, wr = os.pipe()
        screen = stack.enter_context(os.fdopen(master, "rb", buffering=0))
        device = stack.enter_context(os.fdopen(slave, "rb"))
        pipe = stack.enter_context(os.fdopen(rd, "rb", buffering=0))
        writer = stack.enter_context(os.fdopen(wr, "wb", buffering=0))
        writer.write(prefix)
        if case == "preloaded":
            os.write(master, b"old\n")
            wait_for(lambda: queued(device) == 4)

        def attach():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        child = subprocess.Popen(
            [start.WEAVE, "listen", start.SOURCE, "inbox", "--confirm", "--json"],
            cwd=cwd, env=start.env(cwd), stdin=device if case == "tty-stdin" else pipe,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0,
            preexec_fn=attach, pass_fds=(slave,),
        )
        try:
            if case not in ("preloaded", "tty-stdin"):
                prompt = confirm.read_terminal(screen, prompt=True)
                answer = confirm.PROMPT.search(prompt)[1] + b"\n"
                assert queued(pipe) == len(prefix)
                if case == "queued":
                    extra_line(child, screen, device, answer)
                elif case == "raw-answer":
                    tty.setraw(slave, termios.TCSANOW)
                    os.write(master, answer)
                else:
                    os.write(master, answer)
                    # The writer stays open. Zero bytes proves the child read
                    # the prefix and has yet to receive a usable bearer.
                    wait_for(lambda: queued(pipe) == 0)
                    assert not state.exists() and child.poll() is None
                    assert not select.select([child.stdout], [], [], 0)[0]
                    if case == "edit":
                        expected += b"\n"
                        source.write_bytes(expected)
                    elif case == "raw-bearer":
                        # Do not wait for the echoed answer to drain.
                        tty.setraw(slave, termios.TCSANOW)
                    if case == "hangup":
                        screen.close()  # The SSH terminal disappears with stdin still open.
                    elif case == "interrupt":
                        os.write(master, b"\x03")
                    else:
                        writer.write(suffix)
                    if case == "split":
                        assert start.ready_event(child)["event"] == "ready"
                        os.write(master, b"\x03")

            device.close()
            if not screen.closed:
                assert b" to arm" not in confirm.read_terminal(screen)
            out, err = child.communicate(timeout=5)
            start.private(out + err)
            events = [json.loads(line) for line in out.splitlines()]
            assert source.read_bytes() == expected and not (cwd / start.OUTPUT).exists()
            if case == "split":
                assert child.returncode == 130
                assert events == [{"event": "stopped", "reason": "signal", "admitted": 0}]
                assert start.cli(cwd, "runs") == []
                return
            assert not state.exists()
            if case in ("preloaded", "tty-stdin", "queued", "raw-answer"):
                assert queued(pipe) == len(prefix), "bearer consumed before consent"
            if case in ("interrupt", "hangup"):
                assert child.returncode == 130 and all(e.get("error") for e in events)
            else:
                assert child.returncode == 2 and len(events) == 1 and events[0].get("error")
        finally:
            if child.poll() is None:
                child.kill()
            screen.close()
            child.wait(timeout=5)
            child.stdout.close()
            child.stderr.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    start.WEAVE = parser.parse_args().weave.resolve(strict=True)
    start.TOKEN = confirm.hooks.TOKEN
    for case in ("split", "edit", "raw-bearer", "interrupt", "hangup",
                 "preloaded", "tty-stdin", "queued", "raw-answer"):
        with tempfile.TemporaryDirectory(prefix="weave-wait-") as folder:
            cwd = Path(folder).resolve() / "work"
            cwd.mkdir()
            exercise(cwd, case)
            print(f"PASS foreground wait {case}")


if __name__ == "__main__":
    main()
