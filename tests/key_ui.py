"""Only synthetic values, no writes or reads of the user's credential store."""
import argparse
import os
from pathlib import Path
import select
import subprocess
import tempfile
from time import monotonic

from acceptance import Screen

KEY = b"synthetic-weave-do-not-print"


class Redacted(Screen):
    def read_chunk(self):
        data = super().read_chunk()
        assert KEY not in data, "credential leaked to terminal"
        return data


def test_prompt(weave, root, env):
    ui = Redacted([weave, "key", "set"], root, env)
    try:
        data = b""
        limit = monotonic() + 4
        while b"Enter to save" not in data:
            assert select.select([ui.master], [], [], max(0, limit - monotonic()))[0]
            data += ui.read_chunk()
        os.write(ui.master, b"\x1b[200~" + KEY + b"\x1b[201~\x03")
        assert ui.proc.wait(timeout=4) != 0
        while select.select([ui.master], [], [], 0.03)[0]:
            data += ui.read_chunk()
        assert b"cancelled" in data and KEY not in data
    finally:
        ui.abort()


def checks(weave, root):
    env = {**os.environ, "WEAVE_STATE_DIR": str(root / "state"), "OPENAI_API_KEY": KEY.decode()}

    def cli(*cmd, data=b"", ok=False):
        p = subprocess.run([weave, "key", *cmd], cwd=root, env=env, input=data,
                           capture_output=True, timeout=4)
        assert KEY not in p.stderr + p.stdout
        assert (p.returncode == 0) == ok
        return p.stdout

    assert cli("status", ok=True) == b"environment\n"
    cli("set", KEY)
    cli("set", data=KEY + b" A")
    cli("set", data=KEY + b"\n" + KEY)
    cli("set", data=KEY + b"\xff")
    cli("set", data=KEY + b"x" * 4097)
    cli("set", data=b"")
    env["OPENAI_API_KEY"] += " invalid"
    cli("status")
    env["OPENAI_API_KEY"] = KEY.decode()
    test_prompt(weave, root, env)
    for cols, rows in [(22, 9), (105, 35)]:
        path = root / "unpublished.json"
        with Redacted([weave, "edit", "--text", path], root, env, cols=cols, rows=rows) as ui:
            ui.send(b"K")
            ui.tap("Check source")
            ui.find("environment")
            ui.tap("Add or replace")
            ui.find("hidden")
            ui.send(b"\x1b[200~" + KEY + b"\r\n\x1b[201~")
            ui.find("••••")
            ui.tap("Clear", last=True)
            ui.find("Type or paste")
            ui.send(b"\x1b[200~" + KEY + b"\ninvalid\x1b[201~")
            ui.find("Type or paste")
            ui.send(b"\x1b[200~" + KEY + b"\x1b[201~")
            ui.tap("Back", last=True)
            ui.send(b"K")
            if "Remove stored" not in ui.text():
                ui.tap("Next")
            ui.tap("Remove stored")
            ui.tap("Keep key")
        assert not path.exists()
    for path in root.rglob("*"):
        if path.is_file():
            assert KEY not in path.read_bytes()
    print("PASS hidden editor and CLI, cancelled changes, overrides and generic errors")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--weave", type=Path, required=True)
    args = p.parse_args()
    with tempfile.TemporaryDirectory() as root:
        checks(args.weave.resolve(), Path(root))
