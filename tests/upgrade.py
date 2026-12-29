"""Run in the Nix shell with --previous path/to/0.3/weave --weave path/to/0.4/weave."""

import argparse
import json
import os
import subprocess
import sys
import tempfile
from contextlib import chdir, contextmanager
from copy import deepcopy
from pathlib import Path

import recovery
from acceptance import Screen
from recovery import cli

FILE = Path("workflow.json")
DB = Path("state/weave.sqlite3")


def versions():
    for binary, version in ((PREVIOUS, "weave 0.3."), (CURRENT, "weave 0.4.")):
        actual = subprocess.check_output([binary, "--version"], text=True, timeout=10)
        assert actual.startswith(version), (binary, version, actual)


def write_legacy(graph):
    FILE.write_text(json.dumps(graph))
    subprocess.run([PREVIOUS, "layout", FILE], check=True, timeout=10)
    assert all("position" in node for node in json.loads(FILE.read_bytes())["nodes"])


@contextmanager
def upgrade(run, preview=None):
    # Capture the release's own interpretation, including orphaned attempts.
    runs = cli("runs")
    saved = cli("show", run)
    workflow = cli("show", run, "--workflow")
    events = cli("show", run, "--history")
    if preview:
        plan = cli(preview, run, "--dry-run")
    original = FILE.read_bytes()
    journal = DB.read_bytes()

    recovery.WEAVE = CURRENT
    subprocess.run([CURRENT, "validate", FILE], check=True, timeout=10)
    with Screen([CURRENT, "edit", "--text", FILE], Path.cwd()) as ui:
        ui.send(b"u")
        ui.find("Saved runs")
        ui.find(saved["status"])
        ui.send(b"\x1b")
    assert cli("runs") == runs
    assert cli("show", run) == saved
    assert cli("show", run, "--workflow") == workflow
    assert cli("show", run, "--history") == events
    if preview:
        assert cli(preview, run, "--dry-run") == plan
    assert FILE.read_bytes() == original and DB.read_bytes() == journal

    yield saved

    assert FILE.read_bytes() == original
    assert cli("show", run, "--workflow") == workflow
    updated = cli("show", run, "--history")
    assert events and len(updated) > len(events) and updated[:len(events)] == events


def retry_media():
    # The only remaining copy of this non-UTF8 input at upgrade is in state.
    payload = bytes(range(256)) * 4097
    source = Path("source")
    source.write_bytes(payload)
    write_legacy({
        "version": 1,
        "nodes": [
            {"id": "read", "task": {"kind": "file_input", "path": "source", "format": "image"}},
            {"id": "copy", "task": {
                "kind": "shell", "inputs": {"raw": "image"}, "output": "image",
                "command": 'test "$WEAVE_ATTEMPT" = 2 || { cat >/dev/null; exit 7; }; cat',
                "compensate": "cat > undone",
            }},
            {"id": "save", "task": {"kind": "file_output", "path": "dest", "format": "image"}},
        ],
        "edges": [{"from": "read.out", "to": "copy.raw"}, {"from": "copy.out", "to": "save.in"}],
    })
    failed = cli("run", FILE, code=1)
    run = failed["run_id"]
    assert failed["nodes"]["save"]["status"] == "blocked"
    source.unlink()
    with upgrade(run, "retry") as saved:
        assert not Path("dest").exists()
        done = cli("retry", run, "--revision", str(saved["revision"]))
        assert done["success"] and done["nodes"]["read"] == failed["nodes"]["read"]
        assert done["nodes"]["copy"]["attempt"] == 2 and Path("dest").read_bytes() == payload
        assert cli("rollback", run)["status"] == "rolled_back"
        assert Path("undone").read_bytes() == payload


def failed_rollback():
    graph = deepcopy(recovery.GRAPH)
    graph["nodes"][0]["task"]["compensate"] = (
        recovery.TRACE + 'cat > undone; test "$WEAVE_ATTEMPT" = 2'
    )
    write_legacy(graph)
    run = cli("run", FILE)["run_id"]
    failed = cli("rollback", run, code=1)
    assert failed["status"] == "rollback_failed"
    with upgrade(run, "rollback") as saved:
        done = cli("rollback", run, "--revision", str(saved["revision"]))
        assert done["status"] == "rolled_back"
        assert done["rollback"]["use"] == failed["rollback"]["use"]
        assert Path("undone").read_bytes() == b"42"
        assert Path("launches").read_text() == (
            "make forward 1\nuse forward 1\nuse rollback 1\nmake rollback 1\nmake rollback 2\n"
        )


def interrupted():
    write_legacy(recovery.GRAPH)
    run, revision = recovery.crash("run", FILE)
    with upgrade(run) as saved:
        recovery.assert_frozen(run, saved)
        cli("resolve", run, "make", "--revision", revision, "--output", "effect")
        assert cli("resume", run)["success"]
        assert Path("received").read_bytes() == Path("effect").read_bytes()
        assert Path("launches").read_text() == "make forward 1\nuse forward 1\n"


def interrupted_rollback():
    write_legacy(recovery.GRAPH)
    run = cli("run", FILE)["run_id"]
    same, revision = recovery.crash("rollback", run, step="use")
    assert same == run and Path("effect").read_bytes() == b"used"
    with upgrade(run) as saved:
        recovery.assert_frozen(run, saved)
        recovery.finish_undo(run, revision)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--previous", type=Path, required=True)
    parser.add_argument("--weave", type=Path, required=True)
    args = parser.parse_args()
    PREVIOUS = args.previous.resolve(strict=True)
    CURRENT = args.weave.resolve(strict=True)
    if not __debug__:
        sys.exit("Python assertions must be enabled")
    os.environ.clear()
    for test in (versions, retry_media, failed_rollback, interrupted, interrupted_rollback):
        with tempfile.TemporaryDirectory() as tmp, chdir(tmp):
            os.environ.update(PATH="/usr/bin:/bin", HOME=tmp, WEAVE_STATE_DIR=str(Path.cwd() / "state"))
            recovery.WEAVE = PREVIOUS
            test()
            print("PASS upgrade", test.__name__)
