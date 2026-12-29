"""Crash a real Weave driver while its child is waiting for permission to act."""

import argparse
import fcntl
import json
import os
import shlex
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
from pathlib import Path

# The local socket is a barrier. Disconnect means the orphan has finished all
# its work. Never infer readiness or completion from how long the CLI took.
ORPHAN = """
import socket, sys
from pathlib import Path
s = socket.socket(socket.AF_UNIX)
s.settimeout(30)
s.connect("gate")
if s.recv(1) != b"+":
    sys.exit(1)
Path("effect").write_bytes(sys.stdin.buffer.read() or b'{"value":42}'.ljust(1024**2))
"""
TRACE = 'echo "$WEAVE_STEP_ID $WEAVE_PHASE $WEAVE_ATTEMPT" >> launches; '
WAIT = f'if [ -n "$PAUSE" ]; then exec {shlex.quote(sys.executable)} -IBc {shlex.quote(ORPHAN)}; fi; '
GRAPH = {
    "version": 1,
    "nodes": [
        {
            "id": "make",
            "task": {
                "kind": "shell",
                "output": "json",
                "command": TRACE + WAIT + "printf 42",
                "compensate": TRACE + "cat > undone",
            },
        },
        {
            "id": "use",
            "task": {
                "kind": "shell",
                "inputs": {"value": "json"},
                "command": TRACE + "cat > received && printf used",
                "compensate": TRACE + WAIT + "cat > repeated",
            },
        },
    ],
    "edges": [{"from": "make.out", "to": "use.value"}],
}


def cli(*args, code=0):
    p = subprocess.run([WEAVE, *args, "--json"], check=False, capture_output=True, timeout=10)
    assert p.returncode == code, (args, p.returncode, p.stdout[:500], p.stderr[:500])
    result = json.loads(p.stdout)
    if code == 2:
        assert result["success"] is False and result["error"], result
    return result


@contextmanager
def paused(*args):
    with socket.socket(socket.AF_UNIX) as gate:
        gate.bind("gate")
        gate.listen()
        gate.settimeout(10)
        owner = subprocess.Popen(
            [WEAVE, *args, "--json"], env=dict(os.environ, PAUSE="1"), stdout=subprocess.PIPE
        )
        try:
            child, _ = gate.accept()
            with child:
                child.settimeout(10)
                yield owner, child
        finally:
            owner.kill()
            owner.communicate(timeout=5)
            Path("gate").unlink()


def crash(*args, step="make", attempt=1, effect=True):
    undo = args[0] == "rollback"
    section = "rollback" if undo else "nodes"
    with paused(*args) as (owner, child):
        (summary,) = cli("runs")
        run = summary["run_id"]
        live = cli("show", run)
        assert live["status"] == ("rolling_back" if undo else "running")
        intent = live[section][step]
        assert intent["status"] == "running" and intent["attempt"] == attempt
        event = cli("show", run, "--history")[-1]
        assert event["step"] == step and event["record"] == intent
        assert event["phase"] == ("rollback" if undo else "forward")

        for command in ("retry", "resume", "rollback", "forget"):
            cli(command, run, code=2)
        cli("resolve", run, step, "--failed", "--revision", str(live["revision"]), code=2)
        assert cli("show", run) == live

        owner.kill()
        assert owner.wait(timeout=5) == -signal.SIGKILL
        unknown = cli("show", run)
        assert unknown["status"] == ("rollback_interrupted" if undo else "interrupted")
        assert unknown[section][step]["status"] == "unknown"
        assert unknown[section][step]["attempt"] == attempt
        assert unknown["revision"] != live["revision"]
        assert not Path("effect").exists()
        child.sendall(b"+" if effect else b"-")
        assert child.recv(1) == b""
        assert Path("effect").exists() == effect

    # A revision observed before the owner died cannot settle its orphan.
    cli("resolve", run, step, "--failed", "--revision", str(live["revision"]), code=2)
    assert_frozen(run, unknown)
    return run, str(unknown["revision"])


def assert_frozen(run, unknown):
    for command in ("resume", "retry", "rollback", "forget"):
        cli(command, run, code=2)
    cli("retry", run, "--all", code=2)
    assert cli("show", run) == unknown


def forward():
    run, old = crash("run", "test.json", effect=False)
    # Hold a reader claim for the full overlap, even on a serial scheduler.
    with Path("state", f"{run}.lock").open("rb") as reader, ThreadPoolExecutor(2) as pool:
        fcntl.flock(reader, fcntl.LOCK_SH | fcntl.LOCK_NB)
        detail = pool.submit(cli, "show", run)
        (summary,) = pool.submit(cli, "runs").result()
        orphan = detail.result()
        assert orphan["nodes"]["make"]["status"] == "unknown"
        for view in (orphan, summary):
            assert view["status"] == "interrupted" and str(view["revision"]) == old
    resolve = ("resolve", run, "make")
    missing = subprocess.run(
        [WEAVE, *resolve, "--failed"], check=False, capture_output=True, timeout=10
    )
    assert missing.returncode == 2 and b"--revision" in missing.stderr
    failed = cli(*resolve, "--revision", old, "--failed")
    assert failed["nodes"]["make"]["status"] == "failed"
    assert failed["nodes"]["use"]["status"] == "blocked"
    assert Path("launches").read_text() == "make forward 1\n"

    # Same run and same unknown step as before, but a different attempt.
    same, new = crash("retry", run, attempt=2)
    assert same == run and old != new
    cli(*resolve, "--revision", old, "--failed", code=2)
    decide = (*resolve, "--revision", new)
    cli(*decide, "--undone", code=2)
    output = Path("effect").read_bytes()
    assert len(output) == 1024**2
    for bad in (b'"\xff"', b"{", output + b" "):
        Path("bad").write_bytes(bad)
        cli(*decide, "--output", "bad", code=2)
    saved = cli(*decide, "--output", "effect")
    assert saved["nodes"]["make"]["output"].encode() == output
    assert not Path("received").exists()
    assert cli("resume", run)["success"]
    assert Path("received").read_bytes() == output
    assert Path("launches").read_text() == "make forward 1\nmake forward 2\nuse forward 1\n"


def rollback():
    run = cli("run", "test.json")["run_id"]
    same, rev = crash("rollback", run, step="use")
    assert same == run and Path("effect").read_bytes() == b"used"
    finish_undo(run, rev)


def interrupt_undo():
    graph = json.loads(Path("test.json").read_text())
    graph["nodes"][1]["task"]["compensate"] = TRACE + "cat >> effect; " + WAIT
    Path("test.json").write_text(json.dumps(graph))
    run = cli("run", "test.json")["run_id"]
    with paused("rollback", run) as (owner, child):
        assert Path("effect").read_bytes() == b"used"
        owner.send_signal(signal.SIGINT)
        report, _ = owner.communicate(timeout=5)
        assert owner.returncode == 130 and child.recv(1) == b""
    saved = cli("show", run)
    assert saved == json.loads(report) and saved["status"] == "rollback_interrupted"
    assert saved["rollback"]["use"]["status"] == "unknown", saved["rollback"]
    cli("rollback", run, code=2)
    finish_undo(run, str(saved["revision"]))


def finish_undo(run, rev):
    resolve = ("resolve", run, "use", "--revision", rev)
    cli(*resolve, "--output", "effect", code=2)
    saved = cli(*resolve, "--undone")
    assert saved["rollback"]["use"]["status"] == "succeeded"
    assert not Path("undone").exists()
    assert cli("rollback", run)["status"] == "rolled_back"
    assert Path("undone").read_bytes() == b"42"
    assert Path("launches").read_text() == (
        "make forward 1\nuse forward 1\nuse rollback 1\nmake rollback 1\n"
    )


def abandon_pending():
    # IDs set dispatch order with one worker. The independent last step is ready.
    graph = json.loads(Path("test.json").read_text())
    graph["nodes"][0]["task"]["command"] = TRACE + "printf 42"
    graph["nodes"][1]["task"]["command"] = TRACE + WAIT + "cat"
    graph["nodes"].append(
        {"id": "z", "task": {"kind": "shell", "command": TRACE + "echo unwanted >> unwanted"}}
    )
    Path("test.json").write_text(json.dumps(graph))
    run, rev = crash("run", "test.json", "-j1", step="use", effect=False)
    saved = cli("resolve", run, "use", "--revision", rev, "--failed")
    assert saved["status"] == "interrupted" and saved["nodes"]["z"]["status"] == "pending"
    plan = cli("rollback", run, "--dry-run")
    assert plan["skipped"] == ["z"] and plan["execute"] == ["make"]
    assert cli("show", run) == saved

    # A rejected cancellation cannot freeze forward work or launch any undo.
    with reject("z", "cancelled"):
        error = cli("rollback", run, code=2)
        assert "foreign key" in error["error"].lower(), error
        assert cli("show", run) == saved
    assert Path("launches").read_text() == "make forward 1\nuse forward 1\n"
    done = cli("rollback", run, "--revision", str(plan["revision"]))
    assert done["status"] == "rolled_back" and done["nodes"]["z"]["status"] == "cancelled"
    assert not Path("unwanted").exists() and Path("undone").read_bytes() == b"42"
    assert Path("launches").read_text() == "make forward 1\nuse forward 1\nmake rollback 1\n"


@contextmanager
def reject(step, status, phase=None):
    where = f" AND NEW.phase='{phase}'" if phase else ""
    # A deferred FK lets the INSERT succeed and fails the transaction at COMMIT.
    with closing(sqlite3.connect("state/weave.sqlite3")) as db:
        db.executescript(f"""
            CREATE TABLE fault(id TEXT REFERENCES runs(run_id) DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER reject AFTER INSERT ON events
            WHEN NEW.step='{step}' AND json_extract(NEW.record,'$.status')='{status}'{where}
            BEGIN INSERT INTO fault VALUES ('absent'); END;
        """)
        try:
            yield
        finally:
            db.executescript("DROP TRIGGER reject; DROP TABLE fault;")


def two_orphans():
    # A killed owner leaves two real children and two independent intents.
    # One succeeds after the owner dies. The other never produces a value.
    worker = """
import os, socket
from pathlib import Path
step = os.environ['WEAVE_STEP_ID']
with socket.socket(socket.AF_UNIX) as gate:
    gate.settimeout(15)
    gate.connect("pair")
    gate.sendall(step.encode())
    if gate.recv(1) == b"+":
        Path("result").write_bytes(b"first")
"""
    command = TRACE + f'if [ "$WEAVE_ATTEMPT" = 1 ]; then exec {shlex.quote(sys.executable)} -IBc {shlex.quote(worker)}; fi; printf second'
    graph = {"version": 1, "nodes": [
        {"id": name, "task": {"kind": "shell", "command": command}} for name in ("a", "b")
    ], "edges": [{"from": "a.out", "to": "join.a"}, {"from": "b.out", "to": "join.b"}]}
    graph["nodes"].append({"id": "join", "task": {
        "kind": "shell", "command": TRACE + "cat", "inputs": {"a": "text", "b": "text"}
    }})
    Path("test.json").write_text(json.dumps(graph))
    with socket.socket(socket.AF_UNIX) as gate:
        gate.bind("pair")
        gate.listen()
        gate.settimeout(15)
        owner = subprocess.Popen([WEAVE, "run", "test.json", "--json"], stdout=subprocess.PIPE)
        children = {}
        try:
            for _ in range(2):
                connection, _ = gate.accept()
                connection.settimeout(15)
                children[connection.recv(1)] = connection
            (info,) = cli("runs")
            run = info["run_id"]
            owner.kill()
            owner.communicate(timeout=5)
            for name in (b"a", b"b"):
                child = children[name]
                child.sendall(b"+" if name == b"a" else b"-")
                assert child.recv(1) == b""
        finally:
            for child in children.values():
                child.close()
            owner.kill()
            owner.communicate(timeout=5)
    unknown = cli("show", run)
    assert [unknown["nodes"][s]["status"] for s in ("a", "b")] == ["unknown", "unknown"]
    rev = str(unknown["revision"])
    partial = cli("resolve", run, "a", "--revision", rev, "--output", "result")
    assert partial["status"] == "interrupted" and partial["nodes"]["b"]["status"] == "unknown"
    for cmd in ("retry", "resume", "rollback", "forget"):
        cli(cmd, run, code=2)
    cli("resolve", run, "b", "--revision", rev, "--failed", code=2)
    failed = cli("resolve", run, "b", "--revision", str(partial["revision"]), "--failed")
    assert failed["nodes"]["join"]["error"] == "b failed"
    # Two writers previewed the same revision. Exactly one can publish it.
    def retry(_):
        return subprocess.run(
            [WEAVE, "retry", run, "--revision", str(failed["revision"]), "--json"],
            capture_output=True, timeout=15
        )
    with ThreadPoolExecutor(2) as pool:
        answers = list(pool.map(retry, range(2)))
    assert sorted(a.returncode for a in answers) == [0, 2], answers
    done = cli("show", run)
    assert json.loads(done["nodes"]["join"]["output"]) == {"a": "first", "b": "second"}
    assert sorted(Path("launches").read_text().splitlines()) == [
        "a forward 1", "b forward 1", "b forward 2", "join forward 1"
    ]


def lost_media_result(decision):
    graph = {"version": 1, "nodes": [
        {"id": "read", "task": {"kind": "file_input", "path": "source", "format": "image"}},
        {"id": "save", "task": {
            "kind": "file_output", "path": "dest", "format": "image", "overwrite": True,
            "compensate": "cat > undone",
        }},
        {"id": "use", "task": {
            "kind": "shell", "inputs": {"value": "image"}, "command": TRACE + "cat > received",
        }},
    ], "edges": [{"from": "read.out", "to": "save.in"}, {"from": "save.out", "to": "use.value"}]}
    Path("test.json").write_text(json.dumps(graph))
    # Invalid UTF-8 and NULs past the text output limit.
    payload = bytes(range(256)) * 4097
    Path("source").write_bytes(payload)
    dest = Path("dest")
    dest.write_bytes(b"old")
    assert not cli("runs")
    with reject("save", "succeeded"):
        error = cli("run", "test.json", code=2)
    assert "foreign key" in error["error"].lower() and dest.read_bytes() == payload

    # Keep proof of publication while a peer replaces the destination.
    proof = dest.rename("proof")
    dest.write_bytes(b"peer")
    Path("source").unlink()
    (summary,) = cli("runs")
    run = summary["run_id"]
    saved = cli("show", run)
    assert saved["status"] == "interrupted" and saved["nodes"]["save"]["status"] == "unknown"
    assert saved["nodes"]["use"]["status"] == "pending"
    assert_frozen(run, saved)
    assert dest.read_bytes() == b"peer"
    resolve = ("resolve", run, "save", "--revision", str(saved["revision"]))
    if decision == "--output":
        cli(*resolve, "--output", "missing", code=2)
        # Neither a stale destination nor a same-size alternative can stand
        # in for the value known to have reached the native writer.
        cli(*resolve, "--output", dest, code=2)
        Path("wrong").write_bytes(payload[:-1] + b"!")
        cli(*resolve, "--output", "wrong", code=2)
        assert cli("show", run) == saved
        resolved = cli(*resolve, "--output", proof)
        assert resolved["nodes"]["save"]["output"] == saved["nodes"]["read"]["output"]
        assert resolved["nodes"]["save"]["output"]["bytes"] == len(payload)
    else:
        resolved = cli(*resolve, "--failed")
        assert resolved["nodes"]["use"]["status"] == "blocked"
    proof.unlink()
    assert dest.read_bytes() == b"peer" and not Path("received").exists()
    if decision == "--output":
        done = cli("resume", run)
        assert done["nodes"]["save"]["attempt"] == 1 and dest.read_bytes() == b"peer"
    else:
        done = cli("retry", run)
        assert done["nodes"]["save"]["attempt"] == 2 and dest.read_bytes() == payload
    assert done["success"] and Path("received").read_bytes() == payload
    assert Path("launches").read_text() == "use forward 1\n"
    assert cli("rollback", run)["status"] == "rolled_back"
    assert Path("undone").read_bytes() == payload


def lost_undo_result():
    graph = json.loads(Path("test.json").read_text())
    graph["nodes"][1]["task"]["command"] = "cat >/dev/null; exit 1"
    graph["on_failure"] = "rollback"
    Path("test.json").write_text(json.dumps(graph))
    assert not cli("runs")
    with reject("make", "succeeded", phase="rollback"):
        error = cli("run", "test.json", code=2)
    (info,) = cli("runs")
    run = info["run_id"]
    assert run in error["error"] and Path("undone").read_bytes() == b"42"
    saved = cli("show", run)
    assert saved["status"] == "rollback_interrupted" and saved["rollback"]["make"]["status"] == "unknown"
    cli("rollback", run, code=2)
    done = cli("resolve", run, "make", "--revision", str(saved["revision"]), "--undone")
    assert done["status"] == "rolled_back"
    assert Path("launches").read_text() == "make forward 1\nmake rollback 1\n"


def reject_undo():
    graph = json.loads(Path("test.json").read_text())
    hook = graph["nodes"][1]["task"]
    hook["compensate"] = TRACE + "cat >> repeated; exit 1"
    Path("test.json").write_text(json.dumps(graph))
    run = cli("run", "test.json")["run_id"]
    fail = cli("rollback", run, code=1)
    # An aborted retry must not discard the decision to verify attempt one.
    with reject("use", "running"):
        error = cli("rollback", run, code=2)
    saved = cli("show", run)
    assert saved["rollback"] == fail["rollback"]
    assert saved["status"] == "rollback_failed", saved
    assert saved["revision"] == fail["revision"] and run in error["error"]
    assert cli("rollback", run, "--dry-run")["retrying_undo"] == "use"
    cli("resolve", run, "use", "--revision", str(saved["revision"]), "--undone")
    assert cli("rollback", run)["status"] == "rolled_back"
    assert Path("repeated").read_bytes() == b"used"


def reject_commit(status):
    assert cli("runs") == []
    with reject("make", status):
        error = cli("run", "test.json", code=2)
        assert "foreign key" in error["error"].lower(), error
    (summary,) = cli("runs")
    saved = cli("show", summary["run_id"])
    assert not saved["success"] and saved["status"] == "interrupted"
    assert saved["nodes"]["use"]["status"] == "pending"
    assert not Path("received").exists()
    if status == "running":
        assert saved["nodes"]["make"]["status"] == "pending"
        assert not Path("launches").exists()
    else:
        assert saved["nodes"]["make"]["status"] == "unknown"
        assert Path("launches").read_text() == "make forward 1\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--weave", required=True, type=Path)
    WEAVE = parser.parse_args().weave.resolve(strict=True)
    if not __debug__:
        sys.exit("Python assertions must be enabled")
    root = Path.cwd()
    os.environ.pop("PAUSE", None)
    for test, *args in [
        (forward,),
        (rollback,),
        (interrupt_undo,),
        (abandon_pending,),
        (reject_undo,),
        (two_orphans,),
        (lost_media_result, "--output"),
        (lost_media_result, "--failed"),
        (lost_undo_result,),
        (reject_commit, "running"),
        (reject_commit, "succeeded"),
    ]:
        with tempfile.TemporaryDirectory() as tmp:
            try:
                os.chdir(tmp)
                os.environ.update(HOME=tmp, WEAVE_STATE_DIR=str(Path.cwd() / "state"))
                Path("test.json").write_text(json.dumps(GRAPH))
                test(*args)
                print("PASS recovery", test.__name__, *args)
            finally:
                os.chdir(root)
