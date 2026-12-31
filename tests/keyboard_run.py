"""Held Run and Stop must preserve job identity and a pending field over SSH."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from time import monotonic, sleep

from acceptance import Screen
from browser_ui import keys
from inspect_inputs import Clipboard, Kitty
from mcp_handoff import cli
from mcp_stdio import isolated_env
from recording import PATCH, install_review
from triggers_ui import ESC, replace

STOP = b"\x03"


def repeated(ui, gate, runs, calls):
    # A live r opens Inspect. Further repeats there cannot interrupt the task.
    ui.send(b"r")
    ui.wait_for("Node details", timeout=5)
    ui.send(b"r")
    ui.find("Node details")
    first, = runs()
    assert first["status"] == "running"
    ui.send(ESC)
    ui.wait_for("Stop", timeout=5)
    gate.write(b"done\n")
    ui.wait_for("Run complete", timeout=8)
    assert "View" in ui.screen.display[-2], ui.text()

    # A duplicate may arrive after completion, on a different layout.
    ui.resize(*((38, 20) if ui.screen.columns == 22 else (22, 9)))
    ui.frame()
    keys(ui, "rr")
    ui.find("Node details")
    ui.find("succeeded")
    done, = runs()
    assert done["run_id"] == first["run_id"] and done["status"] == "succeeded"
    assert calls.read_bytes() == b"x"
    ui.send(ESC)
    assert "Run" in ui.screen.display[-2], ui.text()
    ui.send(STOP)
    assert ui.proc.poll() is None
    # Viewing and going back allow a deliberate fresh run.
    ui.send(b"r")
    ui.wait_for("Stop", timeout=5)
    gate.write(b"again\n")
    ui.wait_for("Run complete", timeout=8)
    both = runs()
    assert len(both) == len({r["run_id"] for r in both}) == 2 and done in both
    assert all(r["status"] == "succeeded" for r in both)
    assert calls.read_bytes() == b"xx"


def interrupt(ui, path, tap):
    size = ui.screen.columns, ui.screen.lines
    original = path.stat().st_ino, path.read_bytes()
    keys(ui, "ee")
    ui.wait_for("Apply", timeout=5)
    replace(ui, "printf '雪a界'")
    ui.send(b"\x1b[D")
    ui.send(b"\x1b[D")
    ui.send(b"\r")
    ui.wait_for("^C stop · retry Apply", timeout=5)
    x, y = ui.find("Stop")
    assert y == 0
    if tap:
        copy = ui.find("Copy")
        assert copy[1] == 0 and copy[0] > x
        ui.tap((x + 1, y))
    else:
        ui.send(STOP)
    ui.wait_for(lambda _: "Stop" not in ui.screen.display[0], timeout=8)
    ui.find("Apply", last=True)
    if tap:
        ui.tap((x + 1, y))  # Retired Stop cannot apply or cancel.
        assert ui.copied is None and ui.find("Copy") == copy
        ui.tap(copy)
        assert ui.copied == "printf '雪a界'".encode()
    ui.send(STOP)
    ui.find("雪a界")
    ui.resize(20, 7)
    ui.wait_for("Resize", timeout=5)
    ui.send(b"q")
    ui.send(STOP)
    ui.resize(*size)
    ui.wait_for("Apply", timeout=5)
    ui.find("雪a界")
    # Check the insertion point inside the Unicode field, not just its text.
    ui.send(b"!")
    ui.send(b"\r")
    ui.wait_for("Menu", timeout=5)
    assert "*" in ui.screen.display[0], ui.text()
    assert (path.stat().st_ino, path.read_bytes()) == original
    ui.send(b"s")
    ui.wait_for("Saved", timeout=5)
    expected = json.loads(original[1])
    expected["nodes"][0]["task"]["command"] = "printf '雪a!界'"
    assert path.read_bytes() == (json.dumps(expected, ensure_ascii=False, indent=2) + "\n").encode()


def shell(binary, root, screen, width, height, case):
    path = root / "idle.json"
    calls = root / "calls"
    os.mkfifo(root / "gate")
    (root / "bin").mkdir()
    env = {**isolated_env(root), "PATH": str(root / "bin"), "TERM": "xterm-256color",
           "SSH_TTY": "/dev/test"}
    task = {"kind": "shell", "command": "exec 3<gate; printf x >> calls; read line <&3"}
    node = {"id": "one", "task": task, "position": {"x": 7, "y": 2}}
    graph = {"version": 1, "nodes": [node], "edges": []}
    if case == "tap":
        # Wired command fields have a Copy button adjacent to Stop.
        task["inputs"] = {"in": "text"}
        graph["nodes"].append({"id": "start", "task": {"kind": "text_input", "value": "text"},
                               "position": {"x": 2, "y": 10}})
        graph["edges"].append({"from": "start.out", "to": "one.in"})
    original = json.dumps(graph).encode()
    path.write_bytes(original)
    flags = ["--text"] if screen is Clipboard else []
    if width < 124:
        flags.append("--mobile")

    def runs():
        return cli(binary, root, env, "runs", "--json", structured=True)

    with (root / "gate").open("r+b", buffering=0) as gate:
        with screen([binary, "edit", *flags, path], root, env, width, height) as ui:
            ui.send(b"r")
            ui.wait_for("Stop", timeout=5)
            deadline = monotonic() + 8
            while not (calls.exists() and calls.stat().st_size):
                assert monotonic() < deadline, ui.text()
                sleep(0.01)
            if case == "run":
                repeated(ui, gate, runs, calls)
            else:
                interrupt(ui, path, case == "tap")
    if case == "run":
        assert path.read_bytes() == original
    else:
        stopped, = runs()
        assert stopped["status"] == "cancelled" and calls.read_bytes() == b"x"


def review(binary, root):
    work, tools = root / "work", root / "bin"
    work.mkdir()
    tools.mkdir()
    (tools / "git").symlink_to(shutil.which("git"))
    env = {**isolated_env(root), "PATH": str(tools), "GIT_CONFIG_NOSYSTEM": "1",
           "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_DEFAULT_HASH": "sha1", "PLAYBACK_SPEED": "0"}
    calls = work / "calls"
    calls.mkdir()
    install_review(work, tools)  # Closed recordings only.
    subprocess.run(["git", "init", "-q"], cwd=work, env=env, check=True, timeout=5)
    (work / "stats.py").write_text(PATCH.replace(" if values else None", ""))
    subprocess.run(["git", "add", "stats.py"], cwd=work, env=env, check=True, timeout=5)
    source = work / "review.json"
    original = source.read_bytes()
    with Screen([binary, "edit", "--text", "--mobile", source], work, env, 22, 9) as ui:
        ui.send(b"r")
        ui.wait_for("claude failed", timeout=12)
        assert {p.name for p in calls.iterdir()} == {"claude-1", "codex-1"}
        calls.rename(work / "first")
        calls.mkdir()
        keys(ui, "\trr")
        ui.find("Node details")
        ui.find("claude")
        ui.find("failed")
        ui.send(ESC)
    assert source.read_bytes() == original and not list(calls.iterdir())
    saved, = cli(binary, work, env, "runs", "--json", structured=True)
    assert saved["status"] == "failed"
    report = cli(binary, work, env, "show", saved["run_id"], "--json", structured=True)
    assert {k: v["status"] for k, v in report["nodes"].items()} == {
        "diff": "succeeded", "claude": "failed", "codex": "succeeded", "pi": "blocked",
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve(strict=True)
    for renderer in (Clipboard, Kitty):
        for cols, rows in ((22, 9), (38, 20), (124, 35)):
            for scenario in ("run", "stop", "tap"):
                with tempfile.TemporaryDirectory(prefix="weave-keys-") as folder:
                    shell(weave, Path(folder).resolve(), renderer, cols, rows, scenario)
            print(f"PASS {renderer.__name__} {cols}×{rows} repeated Run and interrupted draft")
    with tempfile.TemporaryDirectory(prefix="weave-keys-review-") as folder:
        review(weave, Path(folder).resolve())
    print("PASS repeated Run preserves the failed offline review")
