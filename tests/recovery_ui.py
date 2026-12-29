"""Drive saved runs across CLI and editor processes on real terminals."""

import argparse
import json
import os
import signal
import subprocess
import tempfile
from contextlib import chdir
from pathlib import Path

from acceptance import ROOT, Screen, pipe
from recovery import reject


def hangup_with_unsaved_draft(binary, root, env, cli):
    # An SSH session can end after Run but before Save. Wait for the child's
    # live diagnostic so this exercises a real in-flight invocation.
    path = pipe(
        root, "draft", "printf disk", 5000,
        'if [ "$WEAVE_ATTEMPT" = 1 ]; then cat > observed; '
        'printf "awaiting-%s" hangup >&2; exec sleep 30; fi; cat',
    )
    original = path.read_bytes()
    with Screen([binary, "edit", "--text", path], root, env, cols=38, rows=20) as ui:
        for key in (b"e", b"e", b"\x15", b"\x1b[200~printf unsaved\x1b[201~", b"\r"):
            ui.send(key)
        ui.send(b"\t")
        ui.send(b"r")
        ui.send(b"i")
        ui.wait_for("awaiting-hangup", timeout=8)
        assert (root / "observed").read_text() == "unsaved"
        ui.proc.send_signal(signal.SIGHUP)
        ui.proc.wait(timeout=5)
    (saved,) = cli("runs", path)
    assert saved["status"] == "cancelled"
    run_id = saved["run_id"]
    graph = cli("show", run_id, "--workflow")
    assert graph["nodes"][0]["task"]["command"] == "printf unsaved"
    repaired = cli("retry", run_id, "--from", "sink")
    assert repaired["success"] and repaired["nodes"]["sink"]["output"] == "unsaved"
    assert repaired["nodes"]["draft"]["attempt"] == 1
    assert repaired["nodes"]["sink"]["attempt"] == 2
    assert path.read_bytes() == original
    print("PASS editor SIGHUP, unsaved snapshot and CLI retry with original input")


def scoped_retry(binary, root, env, cli):
    # Both inputs fail. Hold a's second attempt open while inspecting the
    # join so the final report cannot mask a stale live failure reason.
    path = pipe(root, "a", 'test "$WEAVE_ATTEMPT" = 2 && read item < gate', 10000, "cat")
    graph = json.loads(path.read_bytes())
    graph["nodes"].append({"id": "b", "task": {"kind": "shell", "command": "exit 1"}})
    graph["nodes"][1]["task"]["inputs"]["other"] = "text"
    graph["edges"].append({"from": "b.out", "to": "sink.other"})
    path.write_text(json.dumps(graph))
    failed = cli("run", path, "-j1", code=1)
    assert failed["nodes"]["sink"]["error"] == "a failed"
    gate = root / "gate"
    os.mkfifo(gate)
    with os.fdopen(os.open(gate, os.O_RDWR), "wb", buffering=0) as writer:
        with Screen([binary, "edit", path], root, env, cols=38, rows=20) as ui:
            ui.send(b"u")
            ui.send(b"\r")
            ui.tap("Retry selected")
            ui.find("Still failed · b")
            ui.tap("Apply")
            ui.wait_for("running", timeout=5)
            active = cli("show", failed["run_id"])["nodes"]
            assert active["a"]["status"] == "running"
            assert active["sink"]["error"] == "b failed"
            ui.send(b"i")
            ui.send(b"\t")
            ui.find("sink   /")
            ui.find(active["sink"]["error"])
            ui.send(b"\x1b")
            writer.write(b"go\n")
            ui.wait_for("b failed", timeout=5)
    repaired = cli("show", failed["run_id"])["nodes"]
    assert repaired["a"]["status"] == "succeeded" and repaired["b"]["attempt"] == 1
    print("PASS scoped retry shows the remaining blocked input during execution")


def verify_failed_undo(binary, root, env, cli):
    path = pipe(root, "make", "printf ok", 5000, "cat")
    graph = json.loads(path.read_bytes())
    graph["nodes"][0]["task"]["compensate"] = "echo undone >> effects; exit 1"
    path.write_text(json.dumps(graph))
    run_id = cli("run", path)["run_id"]
    assert cli("rollback", run_id, code=1)["status"] == "rollback_failed"
    # A failed commit before a second launch must leave the first attempt
    # available for verification without repeating its effect.
    with chdir(root), reject("make", "running"):
        error = cli("rollback", run_id, code=2)
        assert "foreign key" in error["error"].lower(), error
    with Screen([binary, "edit", path], root, env, cols=38, rows=20) as ui:
        ui.send(b"u")
        ui.send(b"\r")
        ui.tap("Verify failed undo")
        ui.find("make")
        ui.tap("Apply")
        ui.find("Type undone")
        ui.send(b"\x1b[200~undone\x1b[201~")
        ui.tap("Apply")
        ui.find("Resolved")
    verified = cli("show", run_id)
    assert verified["status"] == "rolled_back"
    assert verified["rollback"]["make"]["attempt"] == 1
    assert (root / "effects").read_text() == "undone\n"
    print("PASS verify a failed undo after a retry stops before launch")


def exercise(binary, root):
    env = {
        "PATH": "/usr/bin:/bin",
        "HOME": str(root),
        "WEAVE_STATE_DIR": str(root / "state"),
    }

    def cli(*args, code=0):
        result = subprocess.run(
            [binary, *args, "--json"], cwd=root, env=env, capture_output=True, timeout=10
        )
        assert result.returncode == code, result
        return json.loads(result.stdout)

    path = pipe(
        root,
        "read",
        "echo read >> trace; cat input",
        5000,
        "echo sink >> trace; test -f ready && cat",
    )
    editor = [binary, "edit", path]
    source, ready, trace = (root / name for name in ("input", "ready", "trace"))
    original = "first copy\n"
    source.write_text(original)
    failed = cli("run", path, code=1)
    run_id = failed["run_id"]
    assert failed["nodes"]["sink"]["status"] == "failed"
    ready.touch()
    source.write_text("second copy\n")

    # The same path and node IDs must not authorize a different command.
    initial_graph = path.read_bytes()
    changed = json.loads(initial_graph)
    changed["nodes"][1]["task"]["command"] = "echo changed >> trace"
    path.write_text(json.dumps(changed))
    with Screen(editor, root, env) as ui:
        ui.send(b"u")
        ui.send(b"\r")
        ui.find("Workflow changed")
        assert "Retry failed" not in ui.text(), ui.text()
        ui.send(b"t")
        ui.send(b"y")
        ui.find("Read only")
        assert "Apply" not in ui.text(), ui.text()
        ui.send(b"\x1b")

    graph = json.loads(initial_graph)
    graph["nodes"][0]["position"] = {"x": 14, "y": 8}
    path.write_text(json.dumps(graph))
    with Screen(editor, root, env, cols=22, rows=9) as phone:
        for decision in ("Back", "Apply"):
            phone.tap("Menu")
            phone.tap("Runs & recovery")
            phone.find("Saved runs")
            phone.tap("failed")
            phone.tap("Retry failed")
            phone.find("Run 1 · 1 kept")
            phone.find("Apply")
            phone.tap("Down", last=True)
            phone.find("Kept · read")
            assert trace.read_text() == "read\nsink\n"
            assert cli("show", run_id)["revision"] == failed["revision"]
            phone.tap(decision)
        phone.wait_for("Run complete", timeout=5)
    saved = cli("show", run_id)
    assert saved["success"] and saved["nodes"]["sink"]["output"] == original
    assert trace.read_text() == "read\nsink\nsink\n"
    assert len(cli("runs", path)) == 1
    print("PASS changed plan refused, moved node accepted, 22×9 tap cancel and retry")

    # A new run in the editor uses today's bytes. The CLI can repair it.
    ready.unlink()
    hook = "cat > restored; echo ran-$WEAVE_PHASE"
    with Screen(editor, root, env) as ui:
        ui.send(b"e")
        ui.send(b"b")
        ui.send(f"\x1b[200~{hook}\x1b[201~".encode())
        ui.send(b"\r")
        ui.send(b"s")
        assert json.loads(path.read_bytes())["nodes"][0]["task"]["compensate"] == hook
        ui.send(b"r")
        ui.wait_for("sink failed", timeout=5)
    latest = cli("runs", path)[0]
    assert latest["run_id"] != run_id and latest["status"] == "failed"
    ready.touch()
    source.write_text("third copy\n")
    repaired = cli("retry", latest["run_id"])
    assert repaired["nodes"]["sink"]["output"] == "second copy\n"

    restored = root / "restored"
    with Screen(editor, root, env) as ui:
        ui.send(b"u")
        ui.send(b"\r")
        ui.send(b"b")
        ui.send(b"\x1b[F")  # End reaches the command even after long paths.
        ui.find(hook)
        assert not restored.exists()
        ui.send(b"y")
        ui.wait_for("Rolled back", timeout=5)
        assert restored.read_text() == "second copy\n"
        ui.send(b"i")
        ui.find("ran-rollback")
        ui.send(b"\x1b")

        ready.unlink()
        ui.send(b" ")
        ui.send(b"b")
        ui.send(b"s")
        assert json.loads(path.read_bytes())["on_failure"] == "rollback"
        ui.send(b"r")
        ui.wait_for("Rolled back", timeout=5)
        assert restored.read_text() == "third copy\n"
    print("PASS editor → CLI retry, keyboard rollback preview and automatic rollback")
    scoped_retry(binary, root, env, cli)
    verify_failed_undo(binary, root, env, cli)
    hangup_with_unsaved_draft(binary, root, env, cli)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Python assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, default=ROOT / "target/debug/weave")
    binary = parser.parse_args().weave.resolve(strict=True)
    with tempfile.TemporaryDirectory() as directory:
        exercise(binary, Path(directory))
