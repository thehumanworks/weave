"""A Fresh run of an archived delivery must distinguish the event from the manual sample."""

import argparse
import json
import tempfile
from contextlib import chdir
from pathlib import Path
from time import monotonic, sleep

import trigger_receipts as hooks
from inspect_inputs import Clipboard, Kitty
from recovery_path import ESC, EXAMPLES
from trigger_history import ORIGIN, inspect

SOURCE = (EXAMPLES / "triggers.json").read_bytes()
SAMPLE = json.loads(SOURCE)["nodes"][0]["task"]["value"]
BODY = {"ticket": 765, "title": "Review 🧵"}
KEY = "private-replay-id"
EVENT = {"kind": "webhook", "trigger": "inbox", "delivery_id": KEY, "body": BODY}


def newest(ui, run):
    ui.send(b"u")
    ui.find(run[-8:])
    assert KEY not in ui.text()
    ui.send(b"\r")
    ui.find("Inspect results")
    ui.find("Fresh run")


def check(screen, cols, rows):
    hooks.FILE.write_bytes(SOURCE)
    with hooks.listener() as (_, address):
        run = hooks.post(address, KEY, 202, BODY)
        end = monotonic() + 5
        while (saved := hooks.cli("show", run))["status"] == "running":
            assert monotonic() < end, "delivery did not finish"
            sleep(0.01)
    assert saved["status"] == "succeeded" and saved["trigger"] == ORIGIN
    wire = saved["nodes"]["event"]["output"]
    assert json.loads(wire) == EVENT and SAMPLE["body"]["ticket"] == 42
    assert hooks.cli("retry", run, "--all", "--dry-run")["trigger"] == ORIGIN

    args = [hooks.WEAVE, "edit", *([] if screen is Kitty else ["--text"]),
            *(["--mobile"] if cols < 124 else []), hooks.FILE]
    env = {**hooks.env(), "TERM": "xterm-256color", "SSH_TTY": "/dev/test"}
    with screen(args, Path.cwd(), env, cols, rows) as ui:
        newest(ui, run)
        ui.send(b"i")
        ui.send(b"c")
        assert ui.copied == wire.encode()
        if cols >= 38:
            ui.find('"ticket":765')
            ui.send(b"\x1b[F")
            ui.find('"ticket":42')
            assert "manual sample" in ui.text().lower(), ui.text()
        ui.send(b"C")
        ui.tap("Manual sample")
        assert json.loads(ui.copied) == SAMPLE
        ui.send(ESC)
        newest(ui, run)
        if screen is Kitty:
            ui.tap("Fresh run")
        else:
            ui.send(b"f")
        # Even 22×9 must show the two consequences before Apply.
        ui.find("Saved event")
        assert "effects" in ui.text().lower(), ui.text()
        assert len(hooks.cli("runs", hooks.FILE)) == 1
        if screen is Kitty:
            ui.tap("Apply")
        else:
            ui.send(b"y")
        ui.wait_for("Run complete", timeout=5)
        replay, original = hooks.cli("runs", hooks.FILE)
        again = replay["run_id"]
        assert original["run_id"] == run != again
        assert replay["trigger"] == {**ORIGIN, "replay_of": run}
        newest(ui, again)
        ui.send(ESC)

    repeated = hooks.cli("show", again)
    assert repeated["trigger"] == replay["trigger"] and repeated["status"] == "succeeded"
    assert repeated["nodes"]["received"]["output"] == wire
    assert hooks.cli("show", run) == saved and hooks.FILE.read_bytes() == SOURCE
    with hooks.listener() as (_, address):
        assert hooks.post(address, KEY, 200, BODY) == run
    assert len(hooks.cli("runs", hooks.FILE)) == 2
    manual = hooks.cli("run", hooks.FILE, "--ephemeral")
    assert json.loads(manual["nodes"]["received"]["output"]) == SAMPLE
    if cols == 38:
        changed = json.loads(SOURCE)
        changed["nodes"][0]["task"]["value"] = {}
        hooks.FILE.write_text(json.dumps(changed))
        inspect(repeated, screen, cols, rows, changed=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    hooks.WEAVE = parser.parse_args().weave.resolve(strict=True)
    for renderer in (Clipboard, Kitty):
        for width, height in ((22, 9), (38, 20), (124, 35)):
            with tempfile.TemporaryDirectory(prefix="weave-trigger-replay-") as root, chdir(root):
                check(renderer, width, height)
    print("PASS explicit event replay, persistent origin, original receipt and separate manual sample")
