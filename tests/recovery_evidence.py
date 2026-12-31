"""A stopped restore must never substitute retained results in a terminal review."""

import argparse
import json
import shutil
import tempfile
from pathlib import Path

from acceptance import Screen
from mcp_admission import local_outcome, repair, restore_journal, run
from mcp_operations import PHONE, cli, prepare

ESC = b"\x1b"


def branches(weave, root, *, undo):
    """Two genuine saved runs. Only the retained result differs materially."""
    cwd, state, copy = root / "work", root / "state", root / "second"
    cwd.mkdir()
    tasks = [
        {"id": "read", "task": {"kind": "shell", "command": "echo read >> calls; cat choice",
                                 "compensate": "echo undo >> calls; exit 11"}},
        {"id": "act", "task": {"kind": "shell", "command": "echo act >> calls; test -f ready && cat > received",
                                "inputs": {"in": "text"}}},
        {"id": "out", "task": {"kind": "text_output"}},
    ]
    graph = {"version": 1, "nodes": tasks, "edges": [
        {"from": "read.out", "to": "act.in"}, {"from": "act.out", "to": "out.in"},
    ]}
    (cwd / PHONE).write_text(json.dumps(graph))
    first = run(weave, cwd, state)
    run_id = first["run_id"]
    shutil.copytree(state, copy)

    def make(directory, value):
        (cwd / "choice").write_text(value)
        saved = repair(weave, cwd, directory, first)
        if undo:
            saved = cli(weave, cwd, directory, "rollback", run_id, "--json", code=1, structured=True)
        assert saved["nodes"]["read"]["output"] == value
        return saved

    original = make(state, "choiceA")
    restored = make(copy, "choiceB")
    assert original["run_id"] == restored["run_id"] == run_id
    assert original["revision"] == restored["revision"]
    assert original["status"] == restored["status"] == ("rollback_failed" if undo else "failed")
    assert local_outcome(original) == local_outcome(restored)
    if not undo:
        previews = [cli(weave, cwd, d, "retry", run_id, "--from", "act", "--dry-run",
                        "--json", structured=True) for d in (state, copy)]
        assert previews[0] == previews[1]
        assert previews[0]["execute"] == ["act", "out"] and previews[0]["kept"] == ["read"]
    (cwd / "calls").unlink()
    (cwd / "ready").touch()
    return cwd, state, copy, restored


def inspect_saved(screen, saved):
    for key in (b"u", b"\r"):
        screen.send(key)
    screen.find(f"r{saved['revision']}")


def repeated_undo_confirmation(weave, root):
    cwd, state, _, saved = branches(weave, root, undo=True)
    _, env = prepare(cwd, state)
    with Screen([weave, "edit", "--text", PHONE], cwd, env, cols=22, rows=9) as screen:
        # Menu titles truncate the revision of a rollback_failed run here.
        for key in (b"u", b"\r", b"x", b"y"):
            screen.send(key)
        screen.find("Type undone")
        screen.send(b"\x1b[200~undone\x1b[201~")
        x, y = screen.find("Apply", last=True)
        screen.tap((x + 2, y))
        screen.wait_for("Resolved")
        screen.tap((x + 2, y))
        screen.send(ESC)
    runs = cli(weave, cwd, state, "runs", PHONE, "--json", structured=True)
    assert len(runs) == 1 and runs[0]["run_id"] == saved["run_id"], runs
    assert not (cwd / "calls").exists()


def test_restore(weave, root, stage):
    undo = stage.startswith("undo")
    cwd, state, copy, restored = branches(weave, root, undo=undo)
    _, env = prepare(cwd, state)
    with Screen([weave, "edit", "--text", PHONE], cwd, env, cols=38, rows=20) as screen:
        inspect_saved(screen, restored)
        if undo:
            screen.find("Verify failed undo")
            if stage == "undo-confirm":
                screen.send(b"x")
                screen.find("Verify failed undo")
                screen.send(b"y")
                screen.find("Type undone")
        elif stage == "fresh":
            screen.send(b"f")
            screen.find("Fresh run")
        else:
            screen.send(b"i")
            screen.find("choiceA")
            for key in (b"\t", b"\t", b"f"):
                screen.send(key)
            screen.find("Retry")
            if stage == "apply":
                screen.send(b"s")
                screen.find("Retry selected")
                screen.find("Kept · read")

        # The editor has released its read transaction. All writers stopped
        # before making either copy. Retain the original state directory.
        restore_journal(copy, state)
        if undo and stage == "undo-confirm":
            screen.send(b"undone")
            screen.send(b"\r")
        else:
            screen.send({"preview": b"s", "undo-review": b"x"}.get(stage, b"y"))
        try:
            screen.wait_for("Run changed", timeout=3)
        finally:
            for name in ("calls", "received"):
                assert not (cwd / name).exists(), (stage, name, (cwd / name).read_bytes())
        for _ in range(4):
            screen.send(ESC)

        current = cli(weave, cwd, state, "show", restored["run_id"], "--json", structured=True)
        assert current == restored, (stage, current)
        assert len(cli(weave, cwd, state, "runs", PHONE, "--json", structured=True)) == 1
        if stage == "apply":
            # Deliberately reopen, inspect the new value and consent to it.
            inspect_saved(screen, restored)
            screen.send(b"i")
            screen.find("act")
            screen.send(b"\x1b[Z")
            screen.find("choiceB")
            for key in (b"\t", b"s", b"y"):
                screen.send(key)
            screen.wait_for("Run complete", timeout=5)
            assert (cwd / "received").read_text() == "choiceB"
            assert (cwd / "calls").read_text() == "act\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve()
    for stage in ("apply", "preview", "fresh", "undo-review", "undo-confirm"):
        with tempfile.TemporaryDirectory(prefix="weave-review-") as temp:
            test_restore(weave, Path(temp), stage)
    with tempfile.TemporaryDirectory(prefix="weave-resolve-") as temp:
        repeated_undo_confirmation(weave, Path(temp))
    print("PASS editor review of retained inputs across stopped journal restores")


if __name__ == "__main__":
    main()
