"""Guest-only checks. The host kills QEMU after receiving a CUT line."""

from contextlib import closing
import hashlib
import json
import mmap
import os
import select
import sqlite3
import subprocess
import termios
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


def media_crash():
    # Neither the original source nor the workflow below will survive a boot.
    # All durable data must come from the file outputs and saved run.
    global run
    source = Path("/tmp/clip")
    flow = Path("/tmp/movie.json")
    first, final = Path("export.bin"), Path("copy.bin")
    payload = bytes(range(256)) * 8193
    if stage == 6:
        source.write_bytes(payload)
        flow.write_text(json.dumps({
            "version": 1,
            "nodes": [
                {"id": "read", "task": {"kind": "file_input", "format": "video", "path": str(source)}},
                {"id": "export", "task": {"kind": "file_output", "format": "video", "path": str(first)}},
                {"id": "copy", "task": {"kind": "file_output", "format": "video", "path": str(final)}},
            ],
            "edges": [
                {"from": "read.out", "to": "export.in"},
                {"from": "export.out", "to": "copy.in"},
            ],
        }))
        # As in tests/recovery.py, force a deferred constraint to reject just
        # the success acknowledgement after the filesystem publication.
        with closing(sqlite3.connect(db)) as conn:
            conn.executescript("""
                CREATE TABLE fault(id TEXT REFERENCES runs(run_id) DEFERRABLE INITIALLY DEFERRED);
                CREATE TRIGGER reject AFTER INSERT ON events
                WHEN NEW.step='export' AND json_extract(NEW.record,'$.status')='succeeded'
                BEGIN INSERT INTO fault VALUES ('absent'); END;
            """)
            result = cli("run", str(flow), code=2)
            assert "foreign key" in result["error"].lower()
            assert first.read_bytes() == payload and not final.exists()
            # Avoid reopening SQLite before the cut. Another connection
            # could checkpoint the WAL and flush the underlying volume.
            run = ""
            print("media file published, SQLite acknowledgement rejected")
            cut()

    assert stage in (7, 8)
    assert not source.exists() and not flow.exists()
    assert first.read_bytes() == payload
    (summary,) = cli("runs", str(flow))
    run = summary["run_id"]
    assert not previous_run or run == previous_run
    saved = cli("show", run)
    assert saved["nodes"]["read"]["status"] == "succeeded"
    snapshot = saved["nodes"]["read"]["output"]
    private = db.parent / f"{run}.media"
    assert (private / snapshot["id"]).read_bytes() == payload
    print("media export and private snapshot survived", len(payload), "bytes")
    integrity()
    if stage == 7:
        with closing(sqlite3.connect(db)) as conn:
            conn.executescript("DROP TRIGGER reject; DROP TABLE fault;")
        assert saved["nodes"]["export"]["status"] == "unknown"
        assert saved["nodes"]["copy"]["status"] == "pending"
        assert not final.exists()
        assert not cli("retry", run, "--all", code=2)["success"]
        cli("resolve", run, "export", "--revision", str(saved["revision"]), "--output", str(first))
        final.write_bytes(b"peer")
        refused = cli("resume", run, code=1)
        assert refused["nodes"]["copy"]["status"] == "failed"
        assert final.read_bytes() == b"peer"
        final.unlink()
        assert cli("retry", run, "--from", "copy")["success"]
        assert final.read_bytes() == payload
        print("media resolved publication, refused overwrite and retried writer")
        cut()
    assert saved["success"] and final.read_bytes() == payload
    assert [saved["nodes"][key]["attempt"] for key in ("read", "export", "copy")] == [1, 1, 2]
    cli("forget", run)
    assert not private.exists() and first.read_bytes() == final.read_bytes() == payload
    print("media both exports and attempts 1/1/2 verified, private snapshot forgotten")


def loop_crash():
    global run
    flow = Path("/tmp/loop.json")
    observed = Path("/tmp/round")
    again, done = '{"ok":false}', '{"ok":true}'
    if stage == 8:
        flow.write_text(json.dumps({
            "version": 1,
            "nodes": [
                {"id": "seed", "task": {"kind": "json_input", "value": {"ok": None}}},
                {"id": "cycle", "task": {"kind": "loop", "format": "json", "max_iterations": 3}},
                {"id": "work", "task": {
                    "kind": "shell", "inputs": {"in": "json"}, "output": "json",
                    "command": 'cat > /tmp/round && if test "$WEAVE_STEP_ID" = work/@1; '
                               f"then printf '{again}'; else exec sleep 300; fi",
                }},
                {"id": "pick", "task": {"kind": "decision", "mode": "if", "pointer": "/ok"}},
                {"id": "publish", "task": {
                    "kind": "shell", "inputs": {"in": "json"}, "command": "cat",
                }},
            ],
            "edges": [
                {"from": "seed.out", "to": "cycle.seed"},
                {"from": "cycle.out", "to": "work.in"},
                {"from": "work.out", "to": "pick.in"},
                {"from": "pick.false", "to": "cycle.again"},
                {"from": "pick.true", "to": "publish.in"},
            ],
        }))
        run = ""
        interrupt(["run", str(flow)], observed, again.encode())

    assert not flow.exists() and not observed.exists()
    (summary,) = cli("runs", str(flow))
    run = summary["run_id"]
    assert not previous_run or run == previous_run
    saved = cli("show", run)
    nodes = saved["nodes"]
    first = nodes["pick/@1"]
    assert first["decision"]["selected"] == ["false"]
    assert first["decision"]["reasons"]["false"] == "condition matched"
    assert first["output"] == nodes["cycle/@2"]["output"] == again
    if stage == 9:
        integrity()
        assert nodes["work/@2"]["attempt"] == 1
        assert saved["status"] == "interrupted" and nodes["work/@2"]["status"] == "unknown"
        assert nodes["pick/@2"]["status"] == nodes["publish"]["status"] == "pending"
        for op in ("resume", "retry"):
            assert not cli(op, run, code=2)["success"]
        assert cli("show", run) == saved
        assert not observed.exists()
        proof = Path("/tmp/proof")
        proof.write_text(done)
        cli("resolve", run, "work/@2", "--revision", str(saved["revision"]), "--output", str(proof))
        saved = cli("resume", run)
        nodes = saved["nodes"]
        assert not observed.exists() and nodes["pick/@1"] == first
    assert saved["success"] and nodes["work/@1"]["attempt"] == nodes["work/@2"]["attempt"] == 1
    assert nodes["pick/@2"]["decision"]["selected"] == ["true"]
    assert nodes["pick/@2"]["output"] == nodes["publish"]["output"] == done
    for step in ("cycle/@3", "work/@3", "pick/@3"):
        assert nodes[step]["status"] == "skipped" and nodes[step]["attempt"] == 0
    print("If false, reconciled work/@2, If true, published", done, "and skipped round 3")
    if stage == 9:
        cut()


def browser_crash():
    copy, moved = Path("copy.json"), Path("renamed.json")

    def check_files(expected):
        assert digest() == previous
        for path in (copy, moved):
            if path == expected:
                assert path.read_bytes() == graph.read_bytes()
            else:
                assert not path.exists()

    if stage == 13:
        check_files(None)
        print("delete survived, original intact")
        return
    source, keys, destination = {
        10: (graph, b"bc\r", copy),
        11: (copy, b"bm\r", moved),
        12: (moved, b"bdy", None),
    }[stage]
    check_files(source)
    # Keep the Recent cache in RAM so its own flushes cannot persist an edit.
    master, slave = os.openpty()
    termios.tcsetwinsize(slave, (35, 124))
    editor = subprocess.Popen(
        ["weave", "edit", "--text", source], stdin=slave, stdout=slave, stderr=slave,
        env=dict(os.environ, WEAVE_STATE_DIR="/tmp/editor"),
    )
    # Wait for initial paint and a complete redraw after each key.
    for key in [None, *keys]:
        if key is not None:
            os.write(master, bytes([key]))
        frame = b""
        while b"\x1b[?2026l" not in frame:
            assert select.select([master], [], [], 5)[0], frame[-500:]
            frame += os.read(master, 65536)
    check_files(destination)
    assert editor.poll() is None
    print("editor still active after", source, "->", destination)
    cut()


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
if stage in (3, 5, 9):
    wal_size = Path(str(db) + "-wal").stat().st_size
    assert wal_size > 32
    print("WAL before recovery", wal_size)
if stage in (7, 8):
    media_crash()
if stage in (8, 9, 10):
    loop_crash()
if stage >= 10:
    integrity()
    browser_crash()
    raise SystemExit(0)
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
media_crash()
