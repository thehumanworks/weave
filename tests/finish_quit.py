"""A run may finish while Quit is open. Keep the choice and update its meaning."""

import argparse
import json
import os
from pathlib import Path
import select
import tempfile
from time import monotonic, sleep

from acceptance import Screen
from browser_ui import keys
from graphics import Graphics
from mcp_handoff import cli
from mcp_stdio import isolated_env


def quit_editor(ui, dirty):
    if dirty:
        ui.send(b"q")
        ui.find("Save changes?")
        x, y = ui.find("Save")
        ui.pointer(x, y)
        final = f"\x1b[<0;{x + 1};{y + 1}m".encode()
    else:
        final = b"q"
    # The process can exit partway through reading its final repaint.
    # Drain the PTY and require this gesture alone to cause a clean exit.
    os.write(ui.master, final)
    deadline = monotonic() + 3
    while ui.proc.poll() is None and monotonic() < deadline:
        if select.select([ui.master], [], [], 0.02)[0]:
            ui.read_chunk()
    assert ui.proc.poll() == 0, ui.text()


def exercise(weave, root, screen, cols, rows, dirty):
    path = root / "watch.json"
    # Hold the only worker until the stop decision is visible. Use shell
    # builtins and count launches independently of the journal.
    calls = root / "calls"
    os.mkfifo(root / "gate")
    command = "exec 3<gate; printf x >> calls; read line <&3; exit " + ("0" if dirty else "7")
    task = {"kind": "shell", "command": command}
    graph = {"version": 1, "nodes": [{"id": "peer", "task": task}], "edges": []}
    path.write_text(json.dumps(graph))
    original = path.stat().st_ino, path.read_bytes()
    (root / "bin").mkdir()
    env = {**isolated_env(root), "PATH": str(root / "bin"), "TERM": "xterm-256color"}
    flags = ["--text"] if screen is Screen else []
    if cols < 124:
        flags.append("--mobile")

    def only_run():
        run, = cli(weave, root, env, "runs", "--json", structured=True)
        return run

    with screen([weave, "edit", *flags, path], root, env, cols, rows) as ui:
        if dirty:
            keys(ui, " b")  # Toggle failure policy in the draft.
            assert "*" in ui.screen.display[0], ui.text()
        with (root / "gate").open("r+b", buffering=0) as gate:
            ui.send(b"r")
            ui.wait_for("Stop", timeout=8)
            deadline = monotonic() + 8
            while not (calls.exists() and calls.stat().st_size):
                assert monotonic() < deadline, ui.text()
                sleep(0.01)
            ui.send(b"q")
            ui.wait_for("Stop run and quit?", timeout=8)
            running = only_run()
            assert running["status"] == "running", running
            gate.write(b"done\n")
            ui.wait_for("Save changes?" if dirty else "Run ended", timeout=8)

        top = " ".join(ui.screen.display[:2])
        assert "Stop" not in ui.text(), ui.text()
        if dirty:
            assert "Save" in top and "Discard" in top, ui.text()
        else:
            assert "Quit" in top and "Save" not in top and "Discard" not in top, ui.text()
        assert ui.proc.poll() is None and "Back" in ui.screen.display[-2], ui.text()
        assert (path.stat().st_ino, path.read_bytes()) == original
        finished = only_run()
        assert finished["run_id"] == running["run_id"]
        assert finished["status"] == ("succeeded" if dirty else "failed"), finished

        # Refreshing the question must leave Enter on Back.
        ui.send(b"\r")
        ui.wait_for("Menu", timeout=8)
        assert ("*" in ui.screen.display[0]) == dirty, ui.text()
        assert (path.stat().st_ino, path.read_bytes()) == original
        quit_editor(ui, dirty)

    if dirty:
        saved = json.loads(path.read_bytes())
        assert saved["on_failure"] == "rollback"
        assert saved["nodes"][0]["task"]["command"] == command
    else:
        assert (path.stat().st_ino, path.read_bytes()) == original
    assert calls.read_bytes() == b"x" and only_run() == finished


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    binary = parser.parse_args().weave.resolve(strict=True)
    for renderer in (Screen, Graphics):
        for width, height in ((22, 9), (38, 20), (124, 35)):
            for draft in (False, True):
                with tempfile.TemporaryDirectory(prefix="weave-quit-") as folder:
                    exercise(binary, Path(folder).resolve(), renderer, width, height, draft)
            print(f"PASS {renderer.__name__} {width}×{height} run ends during Quit")
