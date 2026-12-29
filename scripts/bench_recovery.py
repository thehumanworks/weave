#!/usr/bin/env python3
"""Measure local Weave CLI wall time from spawn through JSON receipt and exit.

Each trial uses a new temporary journal. Alternate ephemeral before/after the
two successful durable runs, then fail reviewer b and retry it. The retry
timing excludes the failed invocation. Growth sums logical file lengths after
close, including sidecars. One warm-up is discarded. p95 uses nearest rank.
"""

import argparse
import hashlib
import json
import math
import os
import platform
import subprocess
import tempfile
from pathlib import Path
from statistics import median
from time import perf_counter


def shell(name, command, *ports):
    task = {"kind": "shell", "command": command, "inputs": dict.fromkeys(ports, "text")}
    return {"id": name, "task": task}


GRAPH = {
    "version": 1,
    "nodes": [
        shell("diff", "cat patch"),
        shell("a", "printf A; cat && test ! -f fail_a", "patch"),
        shell("b", "printf B; cat && test ! -f fail_b", "patch"),
        shell("join", "cat", "a", "b"),
    ],
    "edges": [
        {"from": "diff.out", "to": "a.patch"}, {"from": "diff.out", "to": "b.patch"},
        {"from": "a.out", "to": "join.a"}, {"from": "b.out", "to": "join.b"},
    ],
}
PATCH = ("-" + "x" * 62 + "\n+" + "y" * 62 + "\n") * 512
REVIEWS = {"a": "A" + PATCH, "b": "B" + PATCH}
EXPECTED = {"diff": PATCH, **REVIEWS, "join": json.dumps(REVIEWS, separators=(",", ":"))}


def trial(binary, root, reverse):
    (root / "flow.json").write_text(json.dumps(GRAPH))
    (root / "patch").write_text(PATCH)
    results = {}

    def invoke(case, *args):
        state = root / ("unused" if case == "ephemeral" else "state")
        env = {"PATH": os.environ.get("PATH", os.defpath), "HOME": str(root),
               "WEAVE_STATE_DIR": str(state)}

        def size():
            return sum(p.stat().st_size for p in state.rglob("*") if p.is_file())

        before = size()
        start = perf_counter()
        proc = subprocess.run(
            [binary, *args, "--json"], cwd=root, env=env, capture_output=True, timeout=30
        )
        elapsed = (perf_counter() - start) * 1000
        results[case] = (elapsed, size() - before, len(proc.stdout))
        if proc.returncode != (1 if case == "failed" else 0):
            raise RuntimeError(f"{case} exited {proc.returncode}: {proc.stderr[:200]!r}")
        report = json.loads(proc.stdout)
        nodes = report["nodes"]
        if case == "failed":
            if nodes["b"]["status"] != "failed" or nodes["join"]["status"] != "blocked":
                raise RuntimeError("expected b to fail and block join")
        elif not report["success"] or {k: v["output"] for k, v in nodes.items()} != EXPECTED:
            raise RuntimeError(f"incorrect output in {case}")
        if case == "ephemeral" and state.exists():
            raise RuntimeError("ephemeral run created a journal directory")
        return report

    cases = [("durable_first",), ("durable_next",)]
    cases.insert(2 if reverse else 0, ("ephemeral", "--ephemeral"))
    for case, *flags in cases:
        invoke(case, "run", "flow.json", *flags)
    (root / "fail_b").touch()
    failed = invoke("failed", "run", "flow.json")
    # Repeating either successful command would now change the result.
    (root / "fail_b").rename(root / "fail_a")
    (root / "patch").write_text("new input")
    repaired = invoke("retry", "retry", failed["run_id"], "--from", "b")
    attempts = {k: v["attempt"] for k, v in repaired["nodes"].items()}
    if repaired["run_id"] != failed["run_id"] or attempts != dict(diff=1, a=1, b=2, join=1):
        raise RuntimeError("retry did not reuse the original run and successful steps")
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/weave"))
    parser.add_argument("--samples", type=int, default=20)
    args = parser.parse_args()
    if not 1 <= args.samples <= 600:
        parser.error("use 1 to 600 samples")
    binary = args.binary.resolve(strict=True)
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    trials = []
    for i in range(-1, args.samples):
        with tempfile.TemporaryDirectory() as directory:
            sample = trial(binary, Path(directory), i % 2)
            if i >= 0:
                trials.append(sample)
    if hashlib.sha256(binary.read_bytes()).hexdigest() != digest:
        parser.error("binary changed between trials")
    results = []
    for case in trials[0]:
        ms, growth, output = zip(*(t[case] for t in trials))
        results.append({
            "case": case,
            "median_ms": round(median(ms), 3),
            "p95_ms": round(sorted(ms)[math.ceil(0.95 * len(ms)) - 1], 3),
            "median_growth_bytes": median(growth),
            "median_report_bytes": median(output),
        })
        if case.startswith("durable_"):
            overhead = median(t[case][0] - t["ephemeral"][0] for t in trials)
            results[-1]["median_paired_overhead_ms"] = round(overhead, 3)
    print(json.dumps({
        "system": platform.platform(), "binary": binary.name, "sha256": digest,
        "samples": args.samples, "patch_bytes": len(PATCH), "results": results,
    }, indent=2))
