#!/usr/bin/env python3
"""Compare local Weave executions with four workers and fresh state per run.

Measure spawn through exit including --json to a temporary file. wait4 gives
CPU and high-water RSS as reported by the OS. Concurrent RSS is not summed.
State bytes sum logical file lengths after exit, before journal inspection.
Sample transient WAL length every ~2 ms only during an untimed warm-up per
case (a lower bound). Reverse case order on alternate trials.
"""

import argparse
import hashlib
import json
import os
import platform
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing
from pathlib import Path
from statistics import median
from time import perf_counter, sleep


def node(name, kind, **fields):
    return {"id": name, "task": {"kind": kind, **fields}}


def workflow(nodes, edges):
    return {"version": 1, "nodes": nodes,
            "edges": [{"from": src, "to": dst} for src, dst in edges]}


def small():
    graph = json.loads((Path(__file__).resolve().parents[1] / "examples/data.json").read_bytes())
    note, options = (n["task"]["value"] for n in graph["nodes"][:2])
    combined = {"prompt": note, "options": options}
    return graph, dict(note=note, options=options, combine=combined, result=combined)


def fanout(selected=None):
    # The legacy pass-through and If forward identical JSON. Only the latter
    # can suppress consumers. Keep the same node names and topology.
    value = {"approved": True, "item": "local"}
    gate = (node("gate", "json_output") if selected is None else
            node("gate", "decision", mode="if", pointer="/approved"))
    nodes = [node("seed", "json_input", value=value), gate]
    edges = [("seed.out", "gate.in")]
    expected = {"seed": value, "gate": value}
    for i in range(254):
        name = f"publish{i}"
        arm = "out" if selected is None else ("true" if i < selected else "false")
        nodes.append(node(name, "json_output"))
        edges.append((f"gate.{arm}", f"{name}.in"))
        expected[name] = None if arm == "false" else value
    return workflow(nodes, edges), expected


def loop(cap):
    # Same three shell launches at both caps. Verify the previous round's
    # value at every header as well as the final published result.
    command = """read -r input || :
i=${WEAVE_STEP_ID##*@}
done=false
if test "$i" = 3; then done=true; fi
printf '{"round":%s,"done":%s}' "$i" "$done"
"""
    seed = {"round": 0}
    graph = workflow([
        node("seed", "json_input", value=seed),
        node("cycle", "loop", format="json", max_iterations=cap),
        node("work", "shell", inputs={"in": "json"}, output="json", command=command),
        node("gate", "decision", mode="if", pointer="/done"),
        node("publish", "json_output"),
    ], [
        ("seed.out", "cycle.seed"), ("cycle.out", "work.in"), ("work.out", "gate.in"),
        ("gate.false", "cycle.again"), ("gate.true", "publish.in"),
    ])
    expected = {"seed": seed, "publish": {"round": 3, "done": True}}
    previous = seed
    for i in range(1, cap + 1):
        expected[f"cycle/@{i}"] = previous if i <= 3 else None
        previous = {"round": i, "done": i == 3} if i <= 3 else None
        expected[f"work/@{i}"] = expected[f"gate/@{i}"] = previous
    return graph, expected


def verify(report, expected):
    nodes = report["nodes"]
    if not report["success"] or nodes.keys() != expected.keys():
        raise RuntimeError("unexpected run status or expanded nodes")
    for name, value in expected.items():
        step = nodes[name]
        if value is None:
            if step["status"] != "skipped" or step["attempt"] or "output" in step:
                raise RuntimeError(f"unexpected execution of {name}")
        else:
            output = step["output"] if isinstance(value, str) else json.loads(step["output"])
            if step["status"] != "succeeded" or step["attempt"] != 1 or output != value:
                raise RuntimeError(f"incorrect execution of {name}")


def journal(state, report):
    sizes = {p.relative_to(state).as_posix(): p.stat().st_size
             for p in state.rglob("*") if p.is_file()}
    db = state / "weave.sqlite3"
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
        revision, snapshot = conn.execute(
            "SELECT revision, length(snapshot) FROM runs WHERE run_id=?", (report["run_id"],)
        ).fetchone()
        events, records = conn.execute(
            "SELECT count(*), sum(length(CAST(record AS BLOB))) FROM events"
        ).fetchone()
    # Even revision tokens count commits in increments of two, starting at 2.
    if revision != report["revision"] or revision % 2:
        raise RuntimeError("journal revision mismatch")
    commits = revision // 2
    return dict(db_bytes=sizes[db.name], wal_bytes=sizes.get(db.name + "-wal", 0),
                state_bytes=sum(sizes.values()), snapshot_bytes=snapshot,
                event_rows=events, record_bytes=records, commits=commits,
                record_bytes_per_commit=records / commits)


def measure(binary, root, fixture, durable, warmup):
    graph, expected = fixture
    (root / "flow.json").write_text(json.dumps(graph))
    state = root / "state"
    wal = state / "weave.sqlite3-wal"
    env = dict(PATH=os.environ.get("PATH", os.defpath), HOME=str(root), WEAVE_STATE_DIR=str(state))
    args = [binary, "run", "flow.json", "-j4", "--json"]
    if not durable:
        args.append("--ephemeral")
    peak = 0
    with tempfile.TemporaryFile() as log:
        start = perf_counter()
        with subprocess.Popen(args, cwd=root, env=env, stdout=log, stderr=subprocess.STDOUT) as proc:
            while True:
                pid, status, usage = os.wait4(proc.pid, os.WNOHANG if warmup and durable else 0)
                if pid:
                    proc.returncode = os.waitstatus_to_exitcode(status)
                    break
                try:
                    peak = max(peak, wal.stat().st_size)
                except FileNotFoundError:
                    pass
                sleep(.002)
        elapsed = perf_counter() - start
        log.seek(0)
        raw = log.read()
    if proc.returncode:
        raise RuntimeError(f"{args} exited {proc.returncode}: {raw[:1000]!r}")
    report = json.loads(raw)
    verify(report, expected)
    if not durable and state.exists():
        raise RuntimeError("ephemeral run created state")
    metrics = dict(wall_ms=1000 * elapsed, user_ms=1000 * usage.ru_utime,
                   system_ms=1000 * usage.ru_stime, cpu_ms=1000 * (usage.ru_utime + usage.ru_stime),
                   peak_rss_bytes=usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024),
                   report_bytes=len(raw))
    if durable:
        metrics.update(journal(state, report))
    return metrics, peak


def identify(binary):
    return dict(version=subprocess.check_output([binary, "--version"], text=True).strip(),
                sha256=hashlib.sha256(binary.read_bytes()).hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--binary", type=Path, default=Path("target/release/weave"))
    parser.add_argument("--samples", type=int, default=5)
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("samples must be positive")
    binaries = {"baseline": args.baseline.resolve(), "current": args.binary.resolve()}
    identity = {label: identify(path) for label, path in binaries.items()}
    fixtures = {"data": small(), "fanout": fanout(), "if_all": fanout(254),
                "if_half": fanout(127), "loop_cap3": loop(3), "loop_cap84": loop(84)}
    cases = [(name, label, durable) for name in fixtures for durable in (False, True)
             for label in binaries if label == "current" or name in ("data", "fanout")]
    results = []
    trials = {case: [] for case in cases}
    peaks = {}
    for i in range(-1, args.samples):
        for case in reversed(cases) if i % 2 else cases:
            name, label, durable = case
            with tempfile.TemporaryDirectory() as tmp:
                metrics, peak = measure(binaries[label], Path(tmp), fixtures[name], durable, i < 0)
            if i < 0:
                peaks[case] = peak
            else:
                trials[case].append(metrics)
    for case, rows in trials.items():
        name, label, durable = case
        _, expected = fixtures[name]
        result = dict(case=name, binary=label, durable=durable, expanded=len(expected),
                      skipped=sum(v is None for v in expected.values()),
                      median={k: round(median(row[k] for row in rows), 3) for k in rows[0]},
                      wall_ms=[round(row["wall_ms"], 3) for row in rows])
        if name.startswith("loop_"):
            result["iterations"] = sum(k.startswith("cycle/@") and v is not None
                                       for k, v in expected.items())
        if durable:
            result["warmup_sampled_peak_wal_bytes"] = peaks[case]
        results.append(result)
    if any(identify(path) != identity[label] for label, path in binaries.items()):
        parser.error("binary changed during measurement")
    print(json.dumps(dict(system=platform.platform(), binaries=identity,
                          samples=args.samples, jobs=4, results=results), indent=2))


if __name__ == "__main__":
    main()
