#!/usr/bin/env python3
"""Run after cargo build --release. Each trial uses a fresh Weave and a local PTY.

Time from SGR mouse write to the read containing the end of the matching
synchronized update. Includes local scheduling and PTY transport. Excludes
terminal decoding, display, networking and touch. One move in flight, paced
at 60 Hz when possible. Percentiles use nearest rank. CPU and sampled RSS
cover Weave alone during the measurement window. RSS samples can miss
transients. Linux CPU counters are quantized to clock ticks. PTY bytes
include concurrent status frames.
"""

import argparse
import ctypes
import fcntl
import hashlib
import json
import math
import os
import platform
import pty
import re
import select
import shlex
import signal
import struct
import subprocess
import sys
import tempfile
import termios
from pathlib import Path
from time import monotonic

START, END = b"\x1b[?2026h", b"\x1b[?2026l"
APC = re.compile(rb"\x1b_G([^\x1b]*)\x1b\\")
CUP = re.compile(r"\x1b\[(\d+);(\d+)H([^\x1b]*)")
HZ = 60

# A tick records successful writes to both pipes. Stay within the 1 MiB
# stdout limit even if the editor stalls or the harness is interrupted.
PRODUCER = """
import os, time
with open("ticks", "ab", buffering=0) as ticks:
    for i in range(4096):
        for fd in (1, 2):
            os.write(fd, f'{fd} {i:0253d}\\n'.encode())
        ticks.write(b'.')
        time.sleep(.01)
"""


if sys.platform == "darwin":
    LIB = ctypes.CDLL(None, use_errno=True)
    SCALE = (ctypes.c_uint32 * 2)()
    if LIB.mach_timebase_info(SCALE):
        raise OSError("cannot read Mach timebase")


def usage(pid):
    """Return cumulative CPU seconds and current RSS bytes for one process."""
    if sys.platform == "darwin":
        info = (ctypes.c_uint64 * 12)()  # rusage_info_v0, starts with 16-byte UUID
        if LIB.proc_pid_rusage(pid, 0, info):
            raise OSError(ctypes.get_errno(), "cannot read process counters")
        return (info[2] + info[3]) * SCALE[0] / SCALE[1] / 1e9, info[8]
    # /proc/[pid]/stat, fields 14, 15 and 24. Ignore spaces in comm.
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    cpu = (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
    return cpu, int(fields[21]) * os.sysconf("SC_PAGE_SIZE")


class Terminal:
    def __init__(self, fd, kitty, diamond):
        self.label_col = 13 if diamond else 42
        self.handle = self.label_col + 8
        self.fd = fd
        self.kitty = kitty
        self.pending = b""
        self.received = 0
        self.arrival = 0

    def read_until(self, marker, deadline):
        while marker not in self.pending:
            left = deadline - monotonic()
            if left <= 0 or not select.select([self.fd], [], [], left)[0]:
                return None
            chunk = os.read(self.fd, 65536)
            self.arrival = monotonic()
            self.received += len(chunk)
            self.pending += chunk
        data, _, self.pending = self.pending.partition(marker)
        return data

    def expect(self, marker):
        data = self.read_until(marker, monotonic() + 5)
        if data is None:
            raise TimeoutError(f"missing {marker!r}, tail {self.pending[-200:]!r}")
        return data

    def open(self):
        if self.kitty:
            probe = self.expect(b"\x1b[c")
            if not any(b"a=q" in a and b"i=73191;" in a for a in APC.findall(probe)):
                raise RuntimeError("missing Kitty query")
            os.write(self.fd, b"\x1b_Gi=73191;OK\x1b\\\x1b[?62;4;22c")
        self.card(0)

    def card(self, dx):
        """Ignore background frames. Require the card ID at the new location."""
        deadline = monotonic() + 3
        text = b""
        while (data := self.read_until(END, deadline)) is not None:
            if data.count(START) != 1:
                raise RuntimeError("invalid frame boundary")
            frame = data.split(START)[1]
            images = APC.findall(frame)
            if len(images) != frame.count(b"\x1b_G"):
                raise RuntimeError("unterminated Kitty APC")
            # The fixture has only single-cell glyphs. Locate the card label
            # even when the grid diff starts several cells before it.
            text = re.sub(rb"\x1b\[[0-9;]*m", b"", APC.sub(b"", frame))
            for row, col, run in CUP.findall(text.decode()):
                if (
                    row == "14"
                    and "stream" in run
                    and int(col) + run.index("stream") == self.label_col + dx
                ):
                    if self.kitty:
                        if (
                            not images
                            or b"a=T" not in images[0]
                            or b"m=0;" not in images[-1]
                        ):
                            raise RuntimeError(
                                "missing complete Kitty image for movement"
                            )
                    elif images:
                        raise RuntimeError("unexpected image in text mode")
                    return self.arrival
        raise TimeoutError(
            f"missing card frame for offset {dx}, last text {text[-500:]!r}"
        )

    def drain(self, until):
        while self.read_until(END, until) is not None:
            pass


def measure(term, pid, case, samples, ticks):
    if case == "stream":
        os.write(term.fd, b"r")
        deadline = monotonic() + 3
        while not ticks.exists() or ticks.stat().st_size < 2:
            if monotonic() >= deadline:
                raise TimeoutError("streaming shell did not start")
            term.drain(monotonic() + 0.02)
    if case != "idle":
        os.write(term.fd, f"\x1b[<0;{term.handle};14M".encode())
        term.expect(END)

    initial = ticks.stat().st_size if case == "stream" else 0
    cpu0, peak = usage(pid)
    received = term.received
    latencies = []
    start = due = monotonic()
    for i in range(samples):
        if case != "idle":
            dx = 11 - abs(i % 20 - 10)  # 1 … 11 … 2, always finish off the origin
            move = f"\x1b[<32;{term.handle + dx};14M".encode()
            sent = monotonic()
            os.write(term.fd, move)
            latencies.append((term.card(dx) - sent) * 1000)
        due = max(due + 1 / HZ, monotonic())
        term.drain(due)
        cpu, rss = usage(pid)
        peak = max(peak, rss)
    wall = monotonic() - start
    result = {
        "mode": "kitty" if term.kitty else "text",
        "case": case,
        "wall_s": round(wall, 4),
        "cpu_s": round(cpu - cpu0, 6),
        "cpu_pct": round(100 * (cpu - cpu0) / wall, 3),
        "sampled_peak_rss_bytes": peak,
        "pty_bytes_per_s": round((term.received - received) / wall),
    }
    if case == "stream":
        pairs = ticks.stat().st_size - initial
        if pairs < samples // 2 or pairs >= 4096 - initial:
            raise RuntimeError("stream stalled during measurement")
        result["writes_per_pipe"] = pairs
        result["bytes_per_pipe_per_s"] = round(256 * pairs / wall)
    if latencies:
        latencies.sort()
        result["moves_per_s"] = round(samples / wall, 2)
        for p in (50, 95):
            result[f"p{p}_ms"] = round(latencies[math.ceil(p * samples / 100) - 1], 3)
        # Save and quit. A pan could also move the label, but cannot move the
        # node in the persisted document.
        os.write(term.fd, f"\x1b[<0;{term.handle + dx};14mqs".encode())
        expected = {"x": dx, "y": 0}
    else:
        os.write(term.fd, b"q")
        expected = {"x": 0, "y": 0}
    term.expect(b"\x1b[?1049l")
    return result, expected


def trial(binary, kitty, case, samples, diamond=False, scale=1):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "bench.json"
        path.with_name("producer.py").write_text(PRODUCER)
        task = {
            "kind": "shell",
            "command": "exec "
            + shlex.join([sys.executable, "-I", "-S", "producer.py"]),
        }
        node = {"id": "stream", "task": task, "position": {"x": 0, "y": 0}}
        nodes, edges = [node], []
        if diamond:
            for name, y in [("review_a", -6), ("review_b", 6)]:
                nodes.append(
                    {
                        "id": name,
                        "position": {"x": 31, "y": y},
                        "task": {
                            "kind": "shell",
                            "command": "wc -c",
                            "inputs": {"data": "text"},
                        },
                    }
                )
                edges.append({"from": "stream.out", "to": name + ".data"})
                edges.append({"from": name + ".out", "to": "join." + name})
            nodes.append(
                {
                    "id": "join",
                    "position": {"x": 58, "y": -1},
                    "task": {
                        "kind": "shell",
                        "command": "cat",
                        "inputs": {"review_a": "text", "review_b": "text"},
                    },
                }
            )
        path.write_text(json.dumps({"version": 1, "nodes": nodes, "edges": edges}))
        master, slave = pty.openpty()
        try:
            fcntl.ioctl(
                slave,
                termios.TIOCSWINSZ,
                struct.pack("HHHH", 30, 100, 1000 * scale, 600 * scale),
            )
            args = [binary, "edit", *([] if kitty else ["--text"]), path.name]
            with subprocess.Popen(
                args, cwd=directory, stdin=slave, stdout=slave, stderr=slave,
                env={**os.environ, "WEAVE_STATE_DIR": str(path.parent / "state")},
            ) as proc:
                try:
                    term = Terminal(master, kitty, diamond)
                    term.open()
                    result, expected = measure(
                        term, proc.pid, case, samples, path.with_name("ticks")
                    )
                    if proc.wait(timeout=3):
                        raise RuntimeError(f"editor exited with {proc.returncode}")
                    if json.loads(path.read_text())["nodes"][0]["position"] != expected:
                        raise RuntimeError("mouse drag did not move the node")
                    return result
                finally:
                    if proc.poll() is None:
                        proc.send_signal(signal.SIGINT)
                        try:
                            proc.wait(timeout=1)
                        except subprocess.TimeoutExpired:
                            proc.kill()
        finally:
            os.close(master)
            os.close(slave)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/weave"))
    parser.add_argument("--samples", type=int, default=120)
    parser.add_argument(
        "--diamond", action="store_true", help="exercise a four-node fork and join"
    )
    parser.add_argument(
        "--scale",
        type=int,
        choices=(1, 2),
        default=1,
        help="pixel pitch, 10×20 or 20×40",
    )
    args = parser.parse_args()
    if not 10 <= args.samples <= 600:
        parser.error("use 10 to 600 samples")
    binary = args.binary.resolve(strict=True)
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    results = [
        trial(binary, kitty, case, args.samples, args.diamond, args.scale)
        for kitty in (False, True)
        for case in ("idle", "drag", "stream")
    ]
    if hashlib.sha256(binary.read_bytes()).hexdigest() != digest:
        parser.error("binary changed between trials")
    print(
        json.dumps(
            {
                "system": platform.platform(),
                "binary": binary.name,
                "sha256": digest,
                "samples": args.samples,
                "target_hz": HZ,
                "grid": "100x30",
                "pixels": f"{1000 * args.scale}x{600 * args.scale}",
                "fixture": "diamond" if args.diamond else "single",
                "results": results,
            },
            indent=2,
        )
    )
