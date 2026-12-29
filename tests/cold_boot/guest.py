"""Guest-only checks. The host kills QEMU after receiving a CUT line."""

import hashlib
import json
import mmap
import os
import sqlite3
import subprocess
import time
from pathlib import Path

assert os.getuid() == 1000 and Path.cwd() == Path("/disk/test")
params = dict(
    i.split("=", 1)
    for i in Path("/proc/cmdline").read_text().split()
    if i.startswith("weave_")
)
stage = int(params["weave_stage"])
token = params["weave_token"]
print("Linux", os.uname().release, "uid", os.getuid(), "stage", stage)
print(next(s for s in Path("/proc/mounts").read_text().splitlines() if " /disk " in s))
assert Path("/sys/block/vda/queue/write_cache").read_text().strip() == "write back"
subprocess.run(["weave", "--version"], check=True)
os.environ["WEAVE_STATE_DIR"] = "/disk/test/nested/private/state"
canary = Path("control")
graph = Path("test.json")
db = Path(os.environ["WEAVE_STATE_DIR"]) / "weave.sqlite3"
make_undone = Path("/tmp/make-undone")
use_undone = Path("/tmp/use-undone")
use_observed = Path("/tmp/observed")
run = ""


def digest():
    return hashlib.sha256(graph.read_bytes()).hexdigest()


def cut():
    # Force a real disk write without waiting for durability, after the tested operation.
    buf = mmap.mmap(-1, 4096)
    buf[:] = b"DROP-ME-" * 512
    fd = os.open(canary, os.O_WRONLY | os.O_DIRECT)
    assert os.write(fd, buf) == 4096
    print("CUT", digest() + "-" + run, flush=True)
    time.sleep(60)
    raise RuntimeError("host failed to abort QEMU")


def cli(*args, code=0):
    p = subprocess.run(["weave", *args, "--json"], capture_output=True, timeout=5)
    assert p.returncode == code, (args, p.stdout[:600], p.stderr[:600])
    return json.loads(p.stdout)


def interrupt(args, effect, expected):
    owner = subprocess.Popen(["weave", *args, "--json"])
    for i in range(500):
        assert owner.poll() is None
        if effect.exists() and effect.read_bytes() == expected:
            break
        time.sleep(0.01)
    else:
        raise RuntimeError("no effect")
    assert owner.poll() is None and not make_undone.exists()
    print("effect witnessed in guest RAM:", effect, expected, "runner still active")
    cut()


def integrity():
    with sqlite3.connect(db) as conn:
        assert conn.execute("pragma integrity_check").fetchall() == [("ok",)]
        assert conn.execute("pragma foreign_key_check").fetchall() == []
    conn.close()
    print("SQLite integrity and foreign keys OK")


if stage == 1:
    canary.write_bytes(b"BASELINE" * 512)
    graph.write_text(
        json.dumps(
            {
                "version": 1,
                "nodes": [
                    {
                        "id": "make",
                        "task": {
                            "kind": "shell",
                            "command": "printf 42",
                            "output": "json",
                            "compensate": "cat > /tmp/make-undone",
                        },
                    },
                    {
                        "id": "use",
                        "task": {
                            "kind": "shell",
                            "inputs": {"value": "json"},
                            "command": "cat > /tmp/observed && exec sleep 300",
                            "compensate": "cat > /tmp/use-undone && exec sleep 300",
                        },
                    },
                    {
                        "id": "finish",
                        "task": {
                            "kind": "shell",
                            "inputs": {"in": "text"},
                            "command": "cat",
                        },
                    },
                ],
                "edges": [
                    {"from": "make.out", "to": "use.value"},
                    {"from": "use.out", "to": "finish.in"},
                ],
            }
        )
    )
    os.sync()
    old = digest()
    subprocess.run(["weave", "layout", str(graph)], check=True)
    assert digest() != old and all(
        "position" in n for n in json.loads(graph.read_text())["nodes"]
    )
    print("acknowledged layout", digest())
    cut()

previous, previous_run = token.split("-")
assert canary.read_bytes() == b"BASELINE" * 512
assert digest() == previous
print("workflow SHA256 matched", digest(), "control reverted")

if stage == 2:
    interrupt(["run", str(graph)], use_observed, b"42")

assert db.is_file()
if stage in (3, 5):
    wal_size = Path(str(db) + "-wal").stat().st_size
    assert wal_size > 32
    print("WAL before recovery", wal_size)
(summary,) = cli("runs")
run = summary["run_id"]
assert not previous_run or previous_run == run
saved = cli("show", run)
print("run", run, saved["status"], "revision", saved["revision"])
assert (
    saved["nodes"]["make"]["status"] == "succeeded"
    and saved["nodes"]["make"]["output"] == "42"
), saved
if stage in (3, 5):
    undo = stage == 5
    assert saved["status"] == ("rollback_interrupted" if undo else "interrupted")
    step = saved["rollback" if undo else "nodes"]["use"]
    assert step["status"] == "unknown" and step["attempt"] == 1
    history = cli("show", run, "--history")
    phase = "rollback" if undo else "forward"
    assert any(
        e.get("step") == "use"
        and e["phase"] == phase
        and e["record"]["status"] == "running"
        for e in history
    )
    for op in ("resume", "retry", "rollback", "forget"):
        assert cli(op, run, code=2)["success"] is False
    assert (
        cli("show", run) == saved
        and not use_observed.exists()
        and not use_undone.exists()
    )
    print("make=42", phase, "use=unknown#1; resume retry rollback forget rejected")
    integrity()
    resolve = ("resolve", run, "use", "--revision", str(saved["revision"]))
    if undo:
        cli(*resolve, "--undone")
        assert cli("rollback", run)["status"] == "rolled_back"
        assert make_undone.read_bytes() == b"42" and not use_undone.exists()
        print("explicit --undone and continued compensation without replay")
    else:
        Path("/tmp/verified").write_text("verified")
        cli(*resolve, "--output", "/tmp/verified")
        finished = cli("resume", run)
        assert (
            finished["success"] and finished["nodes"]["finish"]["output"] == "verified"
        ), finished
        assert not use_observed.exists()
        print("explicit resolve and resume complete without repeating effect")
    cut()

assert saved["nodes"]["finish"]["output"] == "verified", saved
integrity()
if stage == 4:
    assert saved["success"]
    print("verified completed run with finish=verified")
    interrupt(["rollback", run], use_undone, b"verified")

assert stage == 6 and saved["status"] == "rolled_back"
assert all(saved["rollback"][step]["status"] == "succeeded" for step in ("make", "use"))
print("verified rolled back run and both compensations")
