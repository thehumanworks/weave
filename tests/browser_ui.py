"""Exercise file transitions, gestures and old-source run lookup on real PTYs."""

import argparse
import json
import subprocess
import tempfile
from pathlib import Path

from acceptance import ROOT, Screen
from graphics import Graphics


def keys(ui, seq):
    for key in seq.encode():
        ui.send(bytes([key]))


def enter_path(ui, path):
    ui.send(b"\x15")
    ui.send(b"\x1b[200~" + str(path).encode() + b"\x1b[201~")
    ui.send(b"\r")


def choose(ui, label):
    # Two items per page on a phone. Only select menu rows, never the title.
    for _ in range(32):
        for y, row in enumerate(ui.screen.display[2:-3], 2):
            if label in row:
                ui.tap((row.index(label), y))
                return
        if "Next" not in ui.text():
            break
        ui.tap("Next")
    raise AssertionError(f"Missing choice {label!r}\n{ui.text()}")


def files(ui, label):
    ui.tap("Menu")
    choose(ui, "Files")
    choose(ui, label)


def phone(binary, root, env):
    project = root / "outside"
    project.mkdir()
    source = project / "note.flow"
    source.write_bytes((ROOT / "examples/local.json").read_bytes())
    original = source.read_bytes()
    start = root / "start"
    start.mkdir()
    with Graphics([binary, "edit", "draft"], start, env, cols=22, rows=9) as ui:
        files(ui, "Open")
        for label in ("Parent", "outside/", source.name):
            choose(ui, label)
        ui.find("KITTY")
        ui.find(source.name)
        files(ui, "Duplicate")
        ui.tap("↑")
        ui.tap("↓")
        ui.tap("Apply")
        copy = project / "copy.json"
        assert copy.is_file()
        files(ui, "Rename")
        ui.tap("Apply")
        moved = project / "renamed.json"
        assert moved.is_file() and not copy.exists()
        files(ui, "Delete")
        for _ in range(16):
            if "Cannot undo." in ui.text():
                break
            ui.tap("Down", last=True)
        ui.find("Cannot undo.")
        ui.tap("Back")
        assert moved.is_file()

        files(ui, "Delete")
        erase = ui.find("Delete", last=True)
        ui.pointer(*erase)
        ui.resize(23, 9)
        ui.frame()
        ui.pointer(*erase, "up")
        assert moved.is_file()
        ui.resize(22, 9)
        ui.frame()
        ui.find("Size changed")
        assert "Delete" not in ui.text()
        ui.send(b"y")
        assert moved.is_file()
        ui.tap("Review again")
        ui.find("Delete workflow?")
        ui.tap("Delete", last=True)
        assert not moved.exists()
        ui.find("Files")
        choose(ui, "New")
        ui.tap("Apply")
        assert json.loads((project / "workflow.json").read_bytes())["nodes"] == []
        files(ui, "Recent")
        x, _ = ui.find(source.name)
        assert x == 4, "Recent must show each filename before its directory"
        choose(ui, source.name)
        ui.find(source.name)
        assert source.read_bytes() == original
    print(
        "PASS 22×9 Kitty taps, parent navigation, duplicate, rename, resize and delete"
    )


def global_workflows(binary, root, env):
    project = root / "project"
    project.mkdir()
    source = project / "review.json"
    original = (ROOT / "examples/local.json").read_bytes()
    source.write_bytes(original)
    store = root / ".config/weave/workflows"
    with Screen([binary, "edit", source], project, env, cols=22, rows=9) as ui:
        files(ui, "Global")
        choose(ui, "Copy draft")
        enter_path(ui, "review")
        ui.find("Global")
        copy = store / "review.json"
        assert json.loads(copy.read_bytes())["nodes"]
        files(ui, "Global")
        choose(ui, "New workflow")
        ui.tap("Apply")
        assert json.loads((store / "workflow.json").read_bytes())["nodes"] == []
        files(ui, "Global")
        choose(ui, "review")
        ui.find("Global")
    with Screen([binary, "edit", "--global", "review"], root, env) as ui:
        ui.find("Global · review.json")
        keys(ui, "ds")
        assert len(json.loads(copy.read_bytes())["nodes"]) == len(json.loads(original)["nodes"]) - 1
        keys(ui, "bn\r")
        assert (root / "workflow.json").is_file()
        assert not (store / "workflow-2.json").exists()
    with Screen([binary, "edit", "--global", "review"], root, env) as ui:
        keys(ui, "bdy")
        assert not copy.exists()
        ui.send(b"\x1b")
    assert source.read_bytes() == original
    print("PASS global copy, create, open, edit and delete with a same-named local workflow")


def keyboard(binary, root, env):
    source = root / "source"
    original = (ROOT / "examples/local.json").read_bytes()
    source.write_bytes(original)
    bad = root / "invalid"
    bad.write_text("{")
    with Screen([binary, "edit", "--text", source], root, env) as ui:
        keys(ui, "dbop")
        enter_path(ui, bad)
        ui.find("Unsaved edits")
        keys(ui, "d")
        ui.send(b"\x1b")
        ui.find("* source")
        keys(ui, "z")
        assert "* source" not in ui.text()
        keys(ui, "ybm")
        moved = root / "renamed data"
        enter_path(ui, moved.name)
        assert not source.exists() and moved.read_bytes() == original
        ui.find("* renamed data")
        keys(ui, "z")
        assert "* renamed data" not in ui.text()
        keys(ui, "ybd")
        ui.find("lose edits")
        ui.send(b"\r")
        assert moved.read_bytes() == original
        keys(ui, "bn\r")
        ui.send(b"\r")  # Back is also the default on a dirty switch.
        ui.find("* renamed data")
        assert not (root / "workflow.json").exists()

        moved.write_bytes(original + b"\n")
        keys(ui, "bn\rs")
        ui.find("conflict")
        assert not (root / "workflow.json").exists()
        ui.send(b"\x1b")
        keys(ui, "bc")
        rescued = root / "rescued"
        enter_path(ui, rescued)
        assert (
            len(json.loads(rescued.read_bytes())["nodes"])
            == len(json.loads(original)["nodes"]) - 1
        )
        assert moved.read_bytes() == original + b"\n"

        moved.unlink()
        keys(ui, "br")
        choose(ui, moved.name)
        ui.find("Could not open")
        keys(ui, "x")
        assert moved.name not in ui.text() and not moved.exists()
        ui.send(b"\x1b")
        keys(ui, "bop")
        enter_path(ui, "missing")
        assert not (root / "missing").exists()
        ui.send(b"\x1b")
        ui.find("rescued")
        keys(ui, " c")
        enter_path(ui, "saved as")
        assert (root / "saved as").read_bytes() == rescued.read_bytes()
        keys(ui, "dbn\rs")
        ui.find("workflow.json")
        assert (
            len(json.loads((root / "saved as").read_bytes())["nodes"])
            == len(json.loads(original)["nodes"]) - 2
        )
        keys(ui, "z")
        ui.find("No more history")
    print(
        "PASS dirty switching, rename, undo, stale save, duplicate, forget and save as"
    )


def unavailable(binary, root, env):
    # A broken state directory must not undo a visible filesystem change.
    Path(env["WEAVE_STATE_DIR"]).write_text("unavailable")
    path = root / "workflow.json"
    with Screen([binary, "edit", "--text", path], root, env) as ui:
        keys(ui, "as\rbn\rs")
        ui.find("Recent unavailable")
        assert len(json.loads(path.read_bytes())["nodes"]) == 1
        new = root / "workflow-2.json"
        assert json.loads(new.read_bytes())["nodes"] == []
        keys(ui, "bm\r")
        moved = root / "renamed.json"
        assert moved.exists() and not new.exists()
        keys(ui, "bdy")
        ui.find("Recent unavailable")
        assert not moved.exists()
        ui.send(b"\x1b")
    print("PASS unpublished Save and New, cache failure after rename and delete")


def active(binary, root, env):
    path = root / "running"
    path.write_text(
        json.dumps(
            {
                "version": 1,
                "edges": [],
                "nodes": [
                    {
                        "id": "wait",
                        "task": {"kind": "shell", "command": "exec sleep 30"},
                    }
                ],
            }
        )
    )
    with Screen([binary, "edit", "--text", path], root, env) as ui:
        keys(ui, "r")
        ui.wait_for("RUNNING", timeout=5)
        for key in ("b", "o"):
            keys(ui, key)
            ui.wait_for("Stop the run first", timeout=5)
        ui.send(b"\x03")
        ui.wait_for("Run cancelled", timeout=5)
    print("PASS active run blocks the browser and reload")


def history(binary, root, env):
    def cli(*args):
        return json.loads(
            subprocess.check_output(
                [binary, *args, "--json"], cwd=root, env=env, timeout=10
            )
        )

    old = root / "history"
    old.write_text(
        json.dumps(
            {
                "version": 1,
                "nodes": [
                    {"id": "data", "task": {"kind": "text_input", "value": "data"}},
                    {
                        "id": "out",
                        "task": {
                            "kind": "text_output",
                            "path": "result",
                            "overwrite": True,
                        },
                    },
                ],
                "edges": [{"from": "data.out", "to": "out.in"}],
            }
        )
    )
    run_id = cli("run", old)["run_id"]
    result = root / "result"
    assert result.read_text() == "data"
    result.unlink()
    with Screen([binary, "edit", old], root, env) as ui:
        archive = root / "archive"
        keys(ui, "bm")
        enter_path(ui, archive)
        keys(ui, "ua\rf")
        ui.find("Fresh run")
        # A new alias created during review must invalidate Apply.
        result.hardlink_to(archive)
        keys(ui, "y")
        ui.find("overwrite the workflow")
        assert len(cli("runs", old)) == 1
        result.unlink()
        ui.send(b"\x1b")
        keys(ui, "bm")
        enter_path(ui, result)
        before = result.read_bytes()
        # CLI recovery knows the original path only. Losing Recent or closing
        # the editor must not let an old writer replace the renamed workflow.
        retry = subprocess.run(
            [binary, "retry", run_id, "--all", "--json"],
            cwd=root, env=env, capture_output=True, timeout=10,
        )
        assert result.read_bytes() == before, "retry overwrote the renamed workflow"
        assert retry.returncode == 2 and "overwrite the workflow" in json.loads(retry.stdout)["error"]
        assert len(cli("runs", old)) == 1
        keys(ui, "ua")
        ui.find(old.name)
        keys(ui, "\rf")
        ui.find("overwrite the workflow")
        keys(ui, "y")
        assert result.read_bytes() == before
        keys(ui, "p")
        ui.find(run_id)
        ui.send(b"\x1b")
        keys(ui, "bdy")
        assert not result.exists()
        ui.send(b"\x1b")
        keys(ui, "ua\r")
        ui.find("Read only")
        ui.find(run_id)
        ui.send(b"\x1b")
    assert cli("show", run_id, "--workflow")["nodes"][1]["task"]["path"] == "result"
    print("PASS all runs after rename and delete, saved ID and current workflow guard")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Python assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, default=ROOT / "target/debug/weave")
    binary = parser.parse_args().weave.resolve(strict=True)
    for test in (phone, global_workflows, keyboard, history, active, unavailable):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            test(
                binary,
                root,
                {
                    "HOME": str(root),
                    "WEAVE_STATE_DIR": str(root / "state"),
                    "PATH": "/usr/bin:/bin",
                },
            )
