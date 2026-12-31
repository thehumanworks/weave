#!/usr/bin/env python3
"""Measure archived Inspect latency on a local text PTY in the Nix shell.

Run once to save a failed loop with 1 MiB per successful pass. Each sample
opens a fresh editor against that same journal. Discard one warm-up. Time
from writing a key to reading the end of the matching synchronized frame,
before terminal emulation. This includes local scheduling and PTY transport.
Startup, display, SSH and physical input are excluded. Percentiles use nearest rank.
"""

import argparse
import hashlib
import json
import math
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from time import monotonic

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests"))
from acceptance import Screen


class TimedScreen(Screen):
    def read_chunk(self):
        data = super().read_chunk()
        self.arrival = monotonic()
        return data

    def measure(self, key, matches):
        # Decode the full grid (including delta updates) after taking the
        # timestamp. An unrelated repaint or an unchanged frame cannot pass.
        if matches(self.screen.display):
            raise RuntimeError(f"marker already visible before {key!r}\n{self.text()}")
        start = monotonic()
        os.write(self.master, key)
        while True:
            self.frame(start + 30)
            if matches(self.screen.display):
                if self.arrival <= start:
                    raise RuntimeError(f"stale PTY frame for {key!r}")
                return 1000 * (self.arrival - start)


def fixture(binary, root, mib):
    # One card keeps all the large outputs in the same scrollable inspector.
    # Feedback makes the last (failed) attempt consume the last saved result.
    tools = root / "bin"
    tools.mkdir()
    cat = shutil.which("cat", path=os.defpath) or shutil.which("cat")
    if not cat:
        raise RuntimeError("the local benchmark fixture requires cat")
    (tools / "cat").symlink_to(Path(cat).resolve())
    env = {
        "HOME": str(root), "WEAVE_STATE_DIR": str(root / "state"),
        "PATH": str(tools), "TERM": "xterm-256color",
    }
    failed = f"review/@{mib + 1}"
    emit = tools / "emit"
    emit.write_text(f"""#!/bin/sh
set -eu
echo "$WEAVE_STEP_ID" >> attempts
cat >/dev/null
if test "$WEAVE_STEP_ID" = "{failed}"; then
    printf archive-failure >&2
    exit 17
fi
cat payload
printf 'pass:%-58s\\n' "$WEAVE_STEP_ID"
""")
    emit.chmod(0o700)
    payload = "".join(f"line-{i:05d} " + "x" * 52 + "\n" for i in range(16383))
    (root / "payload").write_text(payload)
    graph = {
        "version": 1,
        "nodes": [{
            "id": "review", "position": {"x": 0, "y": 0},
            "task": {"kind": "shell", "command": "exec emit", "inputs": {"prev": "text"}},
        }],
        "edges": [],
        "loops": [{
            "start": "review", "end": "review", "repeats": mib, "feedback": "review.prev",
        }],
    }
    (root / "bench.json").write_text(json.dumps(graph))
    proc = subprocess.run(
        [binary, "run", "bench.json", "--json"], env=env, cwd=root,
        capture_output=True, timeout=60,
    )
    if proc.returncode != 1:
        raise RuntimeError(f"unexpected exit {proc.returncode}: {proc.stderr[:200]!r}")
    report = json.loads(proc.stdout)
    nodes = report["nodes"]
    for i in range(1, mib + 1):
        step = f"review/@{i}"
        expected = payload + f"pass:{step:<58}\n"
        if nodes[step]["output"] != expected or len(expected) != 1024 ** 2:
            raise RuntimeError(f"wrong archived output for {step}")
    if nodes[failed]["status"] != "failed" or nodes[failed]["stderr"] != "archive-failure":
        raise RuntimeError(f"missing final failure at {failed}")
    return env, report["run_id"], report["revision"], failed


def trial(binary, root, grid, env, run_id, revision, failed, *, verify_tail=None):
    cols, rows = map(int, grid.split("x"))
    args = [binary, "edit", "--text", "bench.json"]
    with TimedScreen(args, root, env, cols=cols, rows=rows) as term:
        term.send(b"u")
        term.find(run_id[-8:])
        opened = term.measure(
            b"\r", lambda lines: f"Run · failed · r{revision}" in lines[0]
            and any("Inspect results" in line for line in lines),
        )
        inspected = term.measure(
            b"i", lambda lines: any(f"{failed} · failed" in line for line in lines)
            and any("archive-failure" in line for line in lines),
        )
        end = term.measure(
            b"\x1b[F", lambda lines: lines[-4].strip() == "Timeout · none"
            and lines[-7].strip() == "exec emit",
        )
        # Up must shift the body down one row, removing the final line.
        # Merely finding the command would also match the preceding End.
        before = term.screen.display
        top = 1 if cols == 22 else 2
        up = term.measure(
            b"\x1b[A", lambda lines: lines[-6].strip() == "exec emit"
            and lines[top + 1:-3] == before[top:-4],
        )
        if verify_tail:
            # During warm-up, check that the footer really follows the last
            # large result. Dropping the output must not look like a speedup.
            for _ in range(24):
                if verify_tail in term.text():
                    break
                term.send(b"\x1b[5~")
            else:
                raise RuntimeError(f"missing output tail {verify_tail}\n{term.text()}")
        term.send(b"i")  # Back to the canvas before the harness quits.
    return {"open_saved": opened, "inspect": inspected, "end": end, "up": up}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=20)
    parser.add_argument("--mib", type=int, choices=range(4, 13), default=4)
    parser.add_argument("--grid", choices=["22x9", "38x20", "124x35"], default="124x35")
    args = parser.parse_args()
    if not 1 <= args.samples <= 600:
        parser.error("use 1 to 600 samples")
    binary = args.binary.resolve(strict=True)
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory(prefix="weave-bench-inspect-") as directory:
        root = Path(directory).resolve()
        saved = fixture(binary, root, args.mib)
        attempts = (root / "attempts").read_bytes()
        trial(binary, root, args.grid, *saved, verify_tail=f"pass:review/@{args.mib}")
        trials = [trial(binary, root, args.grid, *saved) for _ in range(args.samples)]
        if (root / "attempts").read_bytes() != attempts:
            raise RuntimeError("inspection launched workflow commands")
    if hashlib.sha256(binary.read_bytes()).hexdigest() != digest:
        parser.error("binary changed between trials")
    results = []
    for case in trials[0]:
        times = sorted(t[case] for t in trials)
        result = {"case": case}
        for p in (50, 95):
            result[f"p{p}_ms"] = round(times[math.ceil(p * len(times) / 100) - 1], 3)
        results.append(result)
    print(json.dumps({
        "system": platform.platform(), "binary": binary.name, "sha256": digest,
        "grid": args.grid, "mode": "text", "samples": args.samples,
        "successful_passes": args.mib, "output_bytes": args.mib * 1024 ** 2,
        "results": results,
    }, indent=2))


if __name__ == "__main__":
    main()
