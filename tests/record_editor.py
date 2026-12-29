"""Record the native editor writing a listing or replaying the six recorded CLI sessions."""

import argparse
import json
import os
import select
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from acceptance import Screen
from recording import install_review, PATCH, HERE, MODELS

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--weave", type=Path, default=Path("target/debug/weave"))
parser.add_argument("--listing", action="store_true", help="Sketch and run a shell redirect using a wired variable")
parser.add_argument("--verbose", action="store_true")
parser.add_argument("--cast", type=Path, help="Save a paced demo to a new asciinema v2 file")
args = parser.parse_args()
if not __debug__:
    raise SystemExit("Python assertions must be enabled")
binary = args.weave.resolve(strict=True)
if args.cast:
    from asciinema.asciicast.v2 import writer
    if args.cast.exists():
        parser.error("choose a new recording path")
cols, rows = 96, 27


class Take(Screen):
    def __init__(self, *a, **kw):
        self.events = []
        self.captions = []
        self.start = time.monotonic()
        super().__init__(*a, **kw)

    def now(self):
        return time.monotonic() - self.start

    def read_chunk(self):
        chunk = super().read_chunk()
        self.events.append((self.now(), "o", chunk))
        return chunk

    def finish(self):
        self.events.append((self.now(), "i", b"q"))
        os.write(self.master, b"q")
        end = self.now() + 3
        while b"\x1b[?1049l" not in self.pending:
            assert select.select([self.master], [], [], max(0, end - self.now()))[0]
            self.pending += self.read_chunk()
        self.proc.wait(timeout=3)

    def caption(self, text, key=""):
        self.captions.append((round(self.now(), 3), text, key))

    def press(self, ch, wait=0.5, caption=None):
        if caption:
            self.caption(
                caption,
                {"\t": "Tab", "\r": "Enter", "\x1b": "Esc", "\x1b[Z": "Shift Tab"}.get(
                    ch, ch
                ),
            )
        self.events.append((self.now(), "i", ch.encode()))
        self.send(ch.encode())
        self.hold(wait)

    def hold(self, duration):
        if args.verbose:
            print(self.text())
        if args.cast:
            time.sleep(duration)


def record(root):
    work, shim = root / "demo", root / "bin"
    work.mkdir()
    (work / "calls").mkdir()
    shim.mkdir()
    (shim / "git").symlink_to(shutil.which("git"))
    env = dict(
        HOME=str(root),
        PATH=f"{shim}:/usr/bin:/bin",
        TERM="xterm-256color",
        LANG="en_US.UTF-8",
        GIT_CONFIG_NOSYSTEM="1",
        GIT_CONFIG_GLOBAL="/dev/null",
        GIT_DEFAULT_HASH="sha1",
        WEAVE_STATE_DIR=str(root / "state"),
        PLAYBACK_SPEED="0" if not args.cast else "6",
    )
    install_review(work, shim)

    def run(*cmd):
        return subprocess.check_output(cmd, cwd=work, env=env, timeout=5)

    def stage(text):
        (work / "stats.py").write_text(text)
        run("git", "add", "stats.py")
        return run("git", "diff", "--staged").decode()

    run("git", "init", "-q")
    old = stage(PATCH.replace(" if values else None", ""))
    with Take([binary, "edit", "--text", "review.json"], work, env, cols, rows) as ui:
        ui.caption("Two reviewers, one staged diff.")
        ui.hold(1.65)
        ui.press("r", 0, "Run both reviews in parallel.")
        ui.wait_for("claude failed · 1 blocked", timeout=12)
        ui.caption("Codex succeeded. Claude failed.")
        ui.hold(1.0)
        ui.press("\t", 0.5, "Inspect Claude.")
        ui.press("i", 1.5, "Test rejection from Claude. Pi is blocked.")
        ui.find("fixture rejection")
        current = stage(PATCH)
        assert old != current
        ui.caption("Stage an empty-input fix outside Weave.", "git add stats.py")
        ui.hold(1.6)
        ui.press("\x1b", 0.45, "Back to the graph.")

        def retry(name, delay):
            ui.press("u", 0.48, "Recover the saved run.")
            ui.press("\r", 0.78, "Recover the saved run.")
            ui.find("Retry selected · " + name)
            ui.press(
                "s",
                delay,
                "Retry just Pi. Keep both reviews."
                if name == "pi"
                else "Retry Claude with the saved diff. Keep Codex’s review.",
            )
            ui.find("Run 1 · 3 kept" if name == "pi" else "Run 2 · 2 kept")
            ui.find(MODELS[name])
            ui.press("y", 0, "Apply the retry plan.")

        retry("claude", 2.35)
        ui.wait_for("claude failed · 1 blocked", timeout=12)
        ui.hold(0.72)
        ui.press("i", 2.2, "Claude’s weekly limit blocks the retry.")
        ui.find("weekly limit")
        ui.press("\x1b", 0.45, "Back to the graph.")
        retry("claude", 1.4)
        ui.wait_for("pi failed", timeout=12)
        ui.caption("Claude’s recorded test reply unblocks Pi.")
        ui.hold(1.15)
        ui.press("\t", 0.4, "Select Pi.")
        ui.press("\t", 0.5, "Select Pi.")
        ui.press("i", 2.15, "Pi’s session expired. The two reviews are still saved.")
        ui.find("session has expired")
        ui.press("\x1b", 0.45, "Back to the graph.")
        retry("pi", 2.25)
        ui.wait_for("Run complete · 4 succeeded", timeout=12)
        ui.caption("All four steps succeeded in one saved run.")
        ui.hold(1.1)
        ui.press("i", 4.0, "Pi’s test reply covers the original diff.")
        ui.find("average([])")
        ui.find("sized collection")
        ui.press("\x1b", 0.68, "Done. Codex ran once.")
        ui.finish()
        duration = ui.now()
    calls = {p.name for p in (work / "calls").iterdir()}
    assert calls == {p.stem for p in (HERE / "recordings").glob("*.cast")}
    (saved,) = json.loads(run(binary, "runs", "review.json", "--json"))
    result = json.loads(run(binary, "show", saved["run_id"], "--json"))
    assert result["success"] and result["nodes"]["diff"]["output"] == old
    assert {k: v["attempt"] for k, v in result["nodes"].items()} == dict(
        diff=1, codex=1, claude=3, pi=2
    )
    print("PASS one saved run in the editor, two Claude retries and a Pi-only retry")
    save(ui, duration, "Weave · Retry a staged review (offline replay)")


def listing(root):
    env = dict(HOME=str(root), PATH="/usr/bin:/bin", TERM="xterm-256color",
               LANG="en_US.UTF-8", WEAVE_STATE_DIR=str(root / "state"))
    work = root / "demo"
    work.mkdir()
    (work / "meeting notes.txt").touch()
    with Take([binary, "edit", "--text", "listing.json"], work, env, cols, rows) as ui:
        ui.caption("Send a directory listing to a file.")
        ui.hold(1.1)

        def keys(sequence, hint, caption, end=0.7):
            ui.caption(caption, hint)
            for char in sequence:
                ui.press(char, 0.42 if len(sequence) < 5 else 0.105)
            ui.hold(end)

        keys("as\r", "a  s  Enter", "Place a shell on the canvas.")
        keys("ee\x15", "e  e  Ctrl+U", "Edit the command and clear the default.", 0.25)
        keys("ls -la", "ls -la", "List every entry in the working directory.")
        ui.press("\r", 0.55, "Apply the command.")
        keys("as\r", "a  s  Enter", "Place a second shell.")
        ui.press("\t", 0.6, "Select the first shell.")
        ui.press("w", 1, "Choose a receiving input.")
        ui.press("\r", 1.5, "The wire creates an input named shell.")
        ui.find("{{shell.out}}")
        keys("ee", "e  e", "Weave filled in the variable for you.", 1.2)
        keys(" > test.txt", " > test.txt", "Append a space and the file redirect.", 1.35)
        ui.find("{{shell.out}} > test.txt")
        ui.press("\r", 0.65, "Apply the second command.")
        ui.press("s", 0.75, "Save the workflow.")
        ui.press("r", 0, "Run both steps.")
        ui.wait_for("Run complete", timeout=12)
        saved, = json.loads(subprocess.check_output(
            [binary, "runs", "listing.json", "--json"], cwd=work, env=env))
        result = json.loads(subprocess.check_output(
            [binary, "show", saved["run_id"], "--json"], cwd=work, env=env))
        written = (work / "test.txt").read_bytes()
        assert b"meeting notes.txt" in written
        assert written == result["nodes"]["shell"]["output"].encode()
        assert result["nodes"]["shell_2"]["output"] == ""
        ui.caption("Verified test.txt against the first shell’s exact output.")
        ui.hold(1.8)
        ui.press("?", 2.8, "Open the wiring guide for more examples.")
        ui.find("{{shell.out}} > test.txt")
        ui.press("\t", 2.8, "Find the native inputs and outputs on the Data page.")
        ui.find("Text, JSON & files")
        ui.press("\x1b", 1, "Return to the saved graph.")
        ui.finish()
        duration = ui.now()
    print("PASS editor listing → wired variable → test.txt")
    save(ui, duration, "Weave · Send a listing to a file")


def save(ui, duration, title):
    if not args.cast:
        return
    path = args.cast
    metadata = {
        "title": title,
        "duration": round(duration, 3),
        "env": {"TERM": "xterm-256color"},
        "captions": ui.captions,
    }
    with writer(str(path), metadata=metadata, width=cols, height=rows) as cast:
        for ts, k, data in ui.events:
            if k == "o":
                cast.write_stdout(ts, data)
            else:
                cast.write_stdin(ts, data)

    blob = path.read_bytes()
    for token in (
        b"/Users/",
        b"/home/",
        b"/nix/",
        b"localhost",
        b"127.0.0.1",
        b"@",
        b"Bearer ",
        b"sk-",
        b"\xef\xbf\xbd",
    ):
        assert token not in blob, token
    print(f"PASS {duration:.2f}s {len(ui.events)} events {len(blob)} bytes {path}")


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="review-", dir="/tmp") as folder:
        (listing if args.listing else record)(Path(folder))
