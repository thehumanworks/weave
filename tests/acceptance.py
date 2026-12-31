"""End-to-end editor and CLI acceptance on a real PTY. Run in the Nix shell."""

import argparse
import base64
import fcntl
import json
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
from pathlib import Path
from time import monotonic, sleep

import pyte

ROOT = Path(__file__).resolve().parents[1]
END = b"\x1b[?2026l"


class Screen:
    """Drive terminal input and inspect the screen a user would read."""

    def __init__(self, argv, cwd, env=None, cols=124, rows=35):
        self.master, self.slave = pty.openpty()
        self.pending = b""
        self.screen = pyte.Screen(cols, rows)
        self.stream = pyte.ByteStream(self.screen)
        self.resize(cols, rows)
        self.before = termios.tcgetattr(self.slave)
        self.proc = subprocess.Popen(
            argv,
            cwd=cwd,
            env=env,
            stdin=self.slave,
            stdout=self.slave,
            stderr=self.slave,
        )

    def resize(self, cols, rows):
        size = struct.pack("HHHH", rows, cols, 10 * cols, 20 * rows)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, size)
        self.screen.resize(lines=rows, columns=cols)

    def __enter__(self):
        try:
            self.frame()
            return self
        except BaseException:
            self.abort()
            raise

    def __exit__(self, exc, *_):
        try:
            if exc is None:
                self.close()
        finally:
            self.abort()

    def abort(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        os.close(self.master)
        os.close(self.slave)

    def read_chunk(self):
        return os.read(self.master, 65536)

    def close(self):
        if self.proc.poll() is None:
            os.write(self.master, b"q")
        # A final status frame can race Esc. Keep draining repaints while the
        # editor leaves the alternate screen or a full PTY blocks its exit.
        deadline = monotonic() + 3
        while self.proc.poll() is None and monotonic() < deadline:
            if select.select([self.master], [], [], 0.02)[0]:
                self.stream.feed(self.read_chunk())
        assert self.proc.poll() == 0, self.text()
        after = termios.tcgetattr(self.slave)
        # Darwin sets PENDIN when ICANON is restored, until the next read.
        if sys.platform == "darwin":
            after[3] &= ~termios.PENDIN
        assert after == self.before, (self.before, after)

    def frame(self, deadline=None):
        deadline = deadline or monotonic() + 4
        while END not in self.pending:
            if (
                self.proc.poll() is not None
                or not select.select(
                    [self.master], [], [], max(0, deadline - monotonic())
                )[0]
            ):
                raise AssertionError(
                    f"No complete frame. {self.pending[-300:]!r}\n{self.text()}"
                )
            self.pending += self.read_chunk()
            if b"\x1b[c" in self.pending:
                query, _, self.pending = self.pending.partition(b"\x1b[c")
                os.write(self.master, self.reply(query))
        frame, _, self.pending = self.pending.partition(END)
        self.stream.feed(self.decode(frame.replace(b"\x1b[?2026h", b"")))

    def reply(self, query):
        return b"\x1b[?62;22c"

    def decode(self, frame):
        return frame

    def text(self):
        return "\n".join(self.screen.display)

    def wait_for(self, text, timeout=35):
        end = monotonic() + timeout
        test = text if callable(text) else lambda t: text in t
        while not test(self.text()):
            self.frame(end)

    def send(self, keys):
        os.write(self.master, keys)
        self.frame()

    def find(self, label, *, last=False):
        lines = list(enumerate(self.screen.display))
        for y, line in reversed(lines) if last else lines:
            x = line.rfind(label) if last else line.find(label)
            if x >= 0:
                return x, y
        raise AssertionError(f"Missing {label!r}\n{self.text()}")

    def pointer(self, x, y, event="down"):
        btn = 32 if event == "drag" else 0
        suffix = "m" if event == "up" else "M"
        self.send(f"\x1b[<{btn};{x + 1};{y + 1}{suffix}".encode())

    def tap(self, label, last=False):
        x, y = self.find(label, last=last) if isinstance(label, str) else label
        self.pointer(x, y)
        self.pointer(x, y, "up")

    def drag(self, start, end):
        self.pointer(*start)
        self.pointer(*end, "drag")
        self.pointer(*end, "up")


def sketch_and_extend(path: Path, binary: Path) -> dict:
    """Tap only. Then edit the exact saved bytes as an agent would."""
    assert not path.exists()
    with Screen([binary, "edit", path], path.parent, cols=38, rows=20) as phone:
        phone.tap("Add", last=True)
        phone.tap("Staged diff")
        phone.tap((16, 4))
        phone.tap("Add", last=True)
        phone.tap("Claude")
        phone.tap((20, 12))
        phone.tap("●")
        phone.tap("○", last=True)
        phone.tap("Save", last=True)
        phone.wait_for("Saved")
        original = json.loads(path.read_text())
        assert original == json.loads((ROOT / "examples/phone.json").read_text())
        diff, claude = original["nodes"]
        assert diff["task"]["command"] == "git diff --staged"
        assert claude["task"]["kind"] == "claude"
        assert original["edges"] == [{"from": "diff.out", "to": "claude.diff"}]
        assert all("position" in n for n in original["nodes"])

        # An external writer edits the file while the phone still has it open.
        updated = json.loads(path.read_text())
        source = json.loads((ROOT / "examples/review.json").read_text())
        updated["nodes"].extend(source["nodes"][2:])
        updated["edges"].extend(source["edges"][1:])
        # These documents are the actual phone sketch and agent handoff.
        assert updated == source
        path.write_text(json.dumps(updated, indent=2) + "\n")
        phone.tap("Save", last=True)
        phone.wait_for("conflict")
        assert json.loads(path.read_text()) == updated
    print("PASS taps only, staged diff → Claude, external extension and stale writer")
    return updated


# Test doubles stand in for provider tools in the portable suite. They are real
# processes, with stdout, stderr, exit codes, and deliberately gated lifetimes.
REVIEWER = r"""
import json, os, sys, time
from pathlib import Path
def wait(predicate):
    deadline = time.monotonic() + 7
    while not predicate():
        assert time.monotonic() < deadline, "missing parallel peer"
        time.sleep(0.005)
def reaped(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return True
    return False
name = Path(sys.argv[0]).name
folder = Path("observed")
first, outcome, tag = Path("scenario").read_text().split()
data = sys.stdin.buffer.read().decode().split("\n\nInputs (JSON):\n",1)
inputs = json.loads(data[1])
(folder / name).write_text(json.dumps(inputs))
if name != "pi":
    other = "codex" if name == "claude" else "claude"
    (folder / (name + ".pid")).write_text(str(os.getpid()))
    pid_file = folder / (other + ".pid")
    wait(lambda: pid_file.exists() and pid_file.stat().st_size)
    if name != first:
        wait(lambda: reaped(int(pid_file.read_text())))
with (folder / "order").open("a") as trace:
    print(name, file=trace)
print(f"{name} {tag} 'β' $(touch BAD)")
if name == outcome:
    print("synthetic review failure", file=sys.stderr)
    sys.exit(17)
"""


def exercise(binary, root):
    from shutil import rmtree, which

    tools = root / "bin"
    tools.mkdir()
    (tools / "git").symlink_to(which("git"))
    for name in ("claude", "codex", "pi"):
        tool = tools / name
        tool.write_text(f"#!{sys.executable}\n" + REVIEWER)
        tool.chmod(0o700)

    # PATH excludes any real providers. Only staged content should be sent.
    env = {
        "PATH": f"{tools}:/usr/bin:/bin",
        "HOME": str(root),
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "LANG": "en_US.UTF-8",
    }

    def run(*args, check=True):
        return subprocess.run(
            args, cwd=root, capture_output=True, check=check, timeout=18, env=env
        )

    run("git", "init", "-q")
    sample = root / "staged.txt"
    sample.write_text("α $HOME $(touch BAD)\n")
    run("git", "add", sample.name)
    sample.write_text("UNSTAGED\n")
    patch = run("git", "diff", "--staged").stdout.decode()
    assert "touch BAD" in patch and "UNSTAGED" not in patch
    path = root / "review.json"
    graph = sketch_and_extend(path, binary)
    assert all("position" not in n for n in graph["nodes"][2:])
    run(binary, "validate", path)
    observed = root / "observed"

    def scenario(tag, first, fail="ok", ui=None):
        if observed.exists():
            rmtree(observed)
        observed.mkdir()
        (root / "scenario").write_text(f"{first} {fail} {tag}")
        reviewers = [first, "codex" if first == "claude" else "claude"]
        success = fail == "ok"
        if ui:
            ui.send(b"r")
            ui.wait_for(
                "Run complete · 4 succeeded"
                if success
                else f"{fail} failed · 1 blocked"
            )
            if success:
                # The same shortcut now follows View. Inspect before asking
                # for the next run and verify the completed staged input.
                ui.find("View", last=True)
                ui.send(b"r")
                ui.wait_for("Node details")
                ui.find("diff --git a/staged.txt")
                ui.send(b"\x1b")
                ui.find("Run", last=True)
            else:
                ui.send(b"n")
                ui.send(b"\x1b[F")  # End selects Pi.
                ui.send(b"\r")
                ui.send(b"i")
                assert "blocked" in ui.text() and f"{fail} failed" in ui.text(), (
                    ui.text()
                )
                ui.send(b"\x1b")
        else:
            result = run(binary, "run", path, "--json", check=False)
            report = json.loads(result.stdout)
            assert report["success"] == success and result.returncode == (
                0 if success else 1
            ), report
            nodes = report["nodes"]
            assert nodes["diff"]["output"] == patch
            if success:
                assert nodes["pi"]["output"] == f"pi {tag} 'β' $(touch BAD)\n"
            else:
                assert nodes["pi"]["status"] == "blocked"
                assert f"{fail} failed" in nodes["pi"]["error"]
                assert "synthetic review failure" in nodes[fail]["stderr"]
                assert nodes[fail].get("output") is None

        assert not (root / "BAD").exists()
        assert (observed / "order").read_text().splitlines() == reviewers + (
            ["pi"] if success else []
        )
        for name in reviewers:
            assert json.loads((observed / name).read_bytes()) == {"diff": patch}
        if success:
            assert json.loads((observed / "pi").read_bytes()) == {
                name: f"{name} {tag} 'β' $(touch BAD)\n" for name in reviewers
            }
        else:
            assert not (observed / "pi").exists()
        print("PASS", tag, *reviewers, "→", "pi" if success else "pi blocked")

    with Screen([binary, "edit", path], root, env) as ui:
        for node in graph["nodes"]:
            ui.find(node["id"])
        ui.send(b"s")
        saved = json.loads(path.read_text())
        assert (
            saved["nodes"][:2] == graph["nodes"][:2]
            and saved["edges"] == graph["edges"]
        )
        assert all("position" in n for n in saved["nodes"])
        assert [
            {k: v for k, v in n.items() if k != "position"} for n in saved["nodes"][2:]
        ] == graph["nodes"][2:]
        scenario("editor-1", "claude", ui=ui)
        scenario("editor-2", "codex", ui=ui)
        scenario("editor-3", "claude", "claude", ui=ui)
    scenario("cli-1", "codex")
    scenario("cli-2", "claude")
    scenario("cli-3", "claude", "codex")
    assert saved == json.loads(path.read_text())


def gestures(binary, root):
    separate = root / "tap-only.json"
    with Screen([binary, "edit", separate], root, cols=32, rows=12) as ui:
        for item in ("Staged diff", "Claude"):
            ui.tap("Add", last=True)
            ui.tap(item)
            ui.tap("Place here")
        ui.tap("Find", last=True)
        ui.tap("diff")
        ui.tap("●")
        ui.tap("Targets")
        ui.tap("claude · new")
        assert "Review the" in ui.text(), ui.text()
        ui.tap("Save", last=True)
        assert json.loads(separate.read_text())["edges"] == [
            {"from": "diff.out", "to": "claude.diff"}
        ]

    path = root / "keys.json"
    with Screen([binary, "edit", path, "--text"], root, cols=32, rows=12) as ui:
        for key in b"ad\rac\r\tw\rs":
            ui.send(bytes([key]))
        assert json.loads(path.read_text()) == json.loads(separate.read_text())
        ui.send(b"a")
        ui.send(b"s")
        ui.send(b"\x1b")
        ui.find("Review the")
        ui.send(b"e")
        ui.send(b"e")
        ui.send(b"\x15")
        ui.send("\x1b[200~Review '🧩'\nwith care.\x1b[201~".encode())
        ui.send(b"\r")
        ui.send(b"s")
        assert (
            json.loads(path.read_text())["nodes"][1]["task"]["prompt"]
            == "Review '🧩'\nwith care."
        )
    print(
        "PASS 32×12 tap targets, offscreen wiring, keyboard parity, cancellation and Unicode paste"
    )

    path = root / "drag.json"
    with Screen([binary, "edit", path], root, cols=90, rows=24) as ui:
        for item, point in [("Staged diff", (16, 7)), ("Claude", (57, 12))]:
            ui.tap("Add", last=True)
            ui.drag(ui.find(item), point)
        ui.drag(ui.find("●"), ui.find("○", last=True))
        ui.send(b"s")
        before = json.loads(path.read_text())
        assert len(before["edges"]) == 1
        x, y = ui.find("git diff")
        ui.drag((x + 5, y), (x + 9, y + 1))
        ui.send(b"s")
        after = json.loads(path.read_text())
        assert (
            after["nodes"][0]["position"]["x"]
            == before["nodes"][0]["position"]["x"] + 4
        )
        assert after["edges"] == before["edges"]
        ui.send(b"z")
        ui.send(b"s")
        assert json.loads(path.read_text()) == before
        x, y = ui.find("git diff")
        ui.pointer(x + 5, y)
        ui.pointer(x + 48, y + 3, "drag")
        ui.resize(32, 12)
        ui.pointer(x + 48, y + 3, "up")
        ui.wait_for("Find")
        ui.send(b"s")
        assert json.loads(path.read_text()) == before
    print("PASS palette drop, port drag, move, undo and a resize during drag")

    path = root / "watch.json"
    marker = root / "started"
    task = {
        "kind": "shell",
        "command": "touch started && sleep 0.35 && echo diagnosis >&2 && exit 7",
    }
    graph = {"version": 1, "nodes": [{"id": "watch", "task": task}], "edges": []}
    path.write_text(json.dumps(graph))
    with Screen([binary, "edit", path], root, cols=20, rows=7) as ui:
        ui.find("Resize")
        ui.tap((19, 6))
        ui.send(b"r")
        ui.resize(40, 20)
        ui.wait_for("Run")
        run = ui.find("Run", last=True)
        ui.drag(run, (1, 1))
        ui.pointer(*run)
        ui.send(f"\x1b[<32;2;2M\x1b[<32;{run[0] + 1};{run[1] + 1}M".encode())
        ui.pointer(*run, "up")
        ui.send(b"n")
        ui.find("ready")
        assert not marker.exists()
        ui.send(b"\x1b")
        ui.tap("Run", last=True)
        ui.send(b"n")
        ui.wait_for("failed")
        assert marker.exists()
        ui.send(b"\r")
        ui.send(b"i")
        ui.wait_for("diagnosis")
        ui.send(b"\x1b")
        # A node can report a failure before the run has closed its journal.
        # Require the final summary before requesting a clean exit.
        ui.wait_for("watch failed · 0 blocked")
    print(
        "PASS hidden controls, swipe cancellation, live status in Find and per-node diagnostics"
    )

    path = root / "ports.json"
    ports = ["source_branch_context_" + end for end in ("primary", "secondary")]
    sink = {"kind": "shell", "command": "cat", "inputs": dict.fromkeys(ports, "text")}
    path.write_text(
        json.dumps(
            {
                "version": 1,
                "nodes": [
                    {"id": "origin", "task": {"kind": "shell", "command": "echo yes"}},
                    {"id": "summary", "task": sink},
                ],
                "edges": [],
            }
        )
    )
    with Screen([binary, "edit", path], root, cols=22, rows=9) as ui:
        ui.find("Add")
        ui.find("Menu")
        ui.find("Save")
        ui.find("Run")
        ui.send(b"w")
        ui.find("primary")
        ui.tap("secondary")
        ui.tap("Save", last=True)
        assert json.loads(path.read_text())["edges"] == [
            {"from": "origin.out", "to": "summary." + ports[1]}
        ]
        ui.send(b"e")
        ui.send(b"i")
        ui.send(b"\x15")
        ui.send(b"{")
        ui.send(b"}")
        ui.send(b"\r")
        ui.find("Disconnect")
        ui.send(b"\x1b")
    print("PASS narrow toolbar, long port labels and connected input edits")


def edit_wires_and_copy(binary, root):
    # Observe the remote terminal protocol without modifying a desktop clipboard.
    class Clipboard(Screen):
        copied = None

        def decode(self, frame):
            def capture(match):
                self.copied = base64.b64decode(match[1], validate=True)
                return b""

            return re.sub(rb"\x1b\]52;c;([^\x07]*)\x07", capture, frame)

    value = "a 🧵\nsecond line\n\n"
    path = root / "clipboard.json"
    path.write_text(json.dumps({
        "version": 1,
        "nodes": [
            {"id": "src", "position": {"x": 0, "y": 0},
             "task": {"kind": "text_input", "value": value}},
            {"id": "sink", "position": {"x": 36, "y": 0},
             "task": {"kind": "shell", "inputs": {"src": "text"},
                      "template": True, "command": "{{src.out}} | tr a-z A-Z"}},
        ],
        "edges": [{"from": "src.out", "to": "sink.src"}],
    }))
    env = dict(os.environ, SSH_TTY="/dev/test")
    with Clipboard([binary, "edit", path], root, env=env) as ui:
        ui.tap("Copy c")
        assert ui.copied == value.encode()
        ui.tap("Hide I")
        ui.find("Inspect I")
        assert "Hide I" not in ui.text()
        ui.send(b"I")
        ui.find("Hide I")
        ui.send(b"I")
        ui.tap("Inspect I")
        ui.send(b"e")
        ui.send(b"e")
        ui.send(b"!")
        ui.send(b"\x0f")
        assert ui.copied == (value + "!").encode()
        ui.send(b"\x1b")
        ui.tap("─→")  # a routed canvas segment, not the sidebar's port list
        ui.find("Delete wire")
        ui.send(b"\x1b[3~")
        ui.tap("Save", last=True)
        saved = json.loads(path.read_bytes())
        assert not saved["edges"] and len(saved["nodes"]) == 2
        assert saved["nodes"][1]["task"] == {"kind": "shell", "command": "cat | tr a-z A-Z"}
        ui.send(b"r")
        ui.wait_for("Run complete")
        ui.send(b"z")
        ui.send(b"s")
        ui.send(b"r")
        ui.wait_for("Run complete")
        ui.send(b"\t")
        ui.send(b"i")
        ui.send(b"c")
        assert ui.copied == value.upper().encode()
        ui.tap("Blocks")
        ui.tap("Input src")
        assert ui.copied == value.encode()
        ui.tap("Copy", last=True)
        assert ui.copied == value.upper().encode()
        ui.tap("Back")
    print("PASS wire selection, delete, rerun, undo, sidebar and exact clipboard bytes")


def wire_variables(binary, root):
    work = root / "variables"
    work.mkdir()
    path = work / "stream.json"
    (work / "dollar $ and spaces").touch()
    with Screen([binary, "edit", path], work, cols=38, rows=20) as ui:
        ui.tap("Menu")
        ui.tap("Help")
        ui.find("Inputs & outputs")
        ui.find("{{shell.out}} > test.txt")
        ui.tap("Data")
        ui.find("Text, JSON & files")
        ui.tap("Down")
        ui.find("Outputs")
        ui.tap("Keys")
        ui.find("Keyboard shortcuts")
        ui.send(b"\t")
        ui.find("Decisions & loops")
        ui.send(b"\t")
        ui.find("One wire into a shell")
        ui.tap("Back")
        for key in b"as\ree":
            ui.send(bytes([key]))
        ui.tap("Clear")
        ui.send(b"\x1b[200~ls -la\x1b[201~")
        ui.tap("Apply")
        for key in b"as\r":
            ui.send(bytes([key]))
        ui.tap("●")
        ui.tap("○", last=True)
        ui.find("{{shell.out}}")
        ui.send(b"z")
        assert "{{shell.out}}" not in ui.text()
        ui.send(b"y")
        ui.send(b"e")
        ui.tap("Command")
        ui.find("{{shell.out}}")
        ui.tap("Clear")
        ui.tap("Vars")
        ui.tap("{{shell.out}}")
        ui.send(b"\x1b[200~ > test.txt\x1b[201~")
        ui.send(b"\t")
        ui.tap("Back")
        ui.find("{{shell.out}} > test.txt")
        ui.tap("Apply")
        ui.tap("Save", last=True)
        ui.tap("Run", last=True)
        ui.wait_for("Run complete", timeout=8)
    tasks = json.loads(path.read_text())["nodes"]
    assert tasks[1]["task"]["template"] and tasks[1]["task"]["command"] == "{{shell.out}} > test.txt"
    saved, = json.loads(subprocess.check_output([binary, "runs", path, "--json"], cwd=work))
    report = json.loads(subprocess.check_output([binary, "show", saved["run_id"], "--json"], cwd=work))
    written = (work / "test.txt").read_bytes()
    assert b"dollar $ and spaces" in written and written == report["nodes"]["shell"]["output"].encode()
    assert report["nodes"]["shell_2"]["output"] == ""
    with Screen([binary, "edit", path], work, cols=124, rows=35) as ui:
        ui.send(b"\t")
        ui.find("stdin · selected streams")
        ui.send(b"e")
        ui.send(b"e")
        ui.find("{{shell.out}} > test.txt")
        ui.send(b"\x1b")
    print("PASS help, tap wiring, variable insertion and exact file bytes after reopening")


def native_nodes(binary, root):
    work = root / "native"
    work.mkdir()

    def field(ui, value):
        ui.tap("Clear")
        ui.send(b"\x1b[200~" + value.encode() + b"\x1b[201~")
        ui.tap("Apply")

    for key, payload in [
        ("t", "  Snow 雪\n{{literal.out}}\n"),
        ("j", '{"kind":42,"flags":[true,false],"id":184467440737095516199}'),
    ]:
        file = work / f"{key}.json"
        dest = work / f"{key}.result"
        with Screen([binary, "edit", "--text", file], work, cols=38, rows=20) as ui:
            for char in f"ai{key}\ree":
                ui.send(char.encode())
            field(ui, payload)
            for char in f"ao{key}\ree":
                ui.send(char.encode())
            field(ui, dest.name)
            for char in "\tw\rsr":
                ui.send(char.encode())
            ui.wait_for("Run complete")
            assert dest.read_bytes() == payload.encode()
        cfg = json.loads(file.read_bytes())
        assert cfg["edges"][0]["to"].endswith("_output.in")
        assert "template" not in cfg["nodes"][0]["task"]
        with Screen([binary, "edit", file], work, cols=124, rows=35) as ui:
            ui.send(b"e")
            ui.send(b"e")
            ui.find("literal.out" if key == "t" else "184467440737095516199")
            ui.send(b"\x1b")
    print("PASS literal text, exact JSON and optional output paths from phone to desktop")

    file = work / "movie.json"
    src = work / "original.mp4"
    dest = work / "copy.mp4"
    payload = bytes(range(256)) * 4097
    src.write_bytes(payload)
    with Screen([binary, "edit", "--text", file], work, cols=38, rows=20) as ui:
        for palette, row, path in (("Inputs", 4, src), ("Outputs", 12, dest)):
            ui.tap("Add", last=True)
            ui.tap(palette)
            ui.tap("File")
            ui.tap((14, row))
            ui.tap("Menu")
            ui.tap("Edit node")
            ui.tap("Format")
            ui.tap("video")
            ui.tap("Menu")
            ui.tap("Edit node")
            ui.tap("File path")
            field(ui, path.name)
        assert "+ in" not in ui.text()
        ui.drag(ui.find("●"), ui.find("○"))
        ui.find("file_input → file_output.in")
        ui.tap("Save")
        ui.tap("Run")
        ui.wait_for("Run complete")
        assert dest.read_bytes() == payload
        ui.send(b"\r")
        ui.find(f"video · {len(payload)} bytes")
        ui.tap("Back")
        src.write_bytes(b"new\xff")
        ui.tap("Run", last=True)
        # The node can fail a frame before the worker has closed its journal
        # and the editor has enabled configuration changes.
        ui.wait_for("file_output failed · 0 blocked")
        assert dest.read_bytes() == payload
        ui.tap("Menu")
        ui.tap("Edit node")
        ui.tap("Overwrite")
        ui.tap("Save", last=True)
        ui.tap("Run", last=True)
        ui.wait_for("Run complete")
        assert dest.read_bytes() == src.read_bytes()
    tasks = [n["task"] for n in json.loads(file.read_bytes())["nodes"]]
    assert [t["format"] for t in tasks] == ["video", "video"]
    assert tasks[1]["overwrite"] is True
    with Screen([binary, "edit", "--text", file], work, cols=22, rows=9) as ui:
        ui.send(b"?")
        ui.tap("Data", last=True)
        ui.find("Text, JSON & files")
        ui.tap("Keys", last=True)
        ui.find("Keyboard shortcuts")
        ui.tap("Flow", last=True)
        ui.find("Decisions & loops")
        ui.tap("Down", last=True)
        ui.tap("I/O", last=True)
        ui.find("Inputs & outputs")
        ui.tap("Back")
    print("PASS video ports, drag wiring, media summary, overwrite guard and 22×9 tap help")


def presets(binary, root):
    path = root / "preset.json"
    with Screen([binary, "edit", path], root, cols=36, rows=22) as ui:
        for key in b"as\rep\r":
            ui.send(bytes([key]))
        ui.send(b"a")
        ui.tap("Use shell_preset")
        ui.send(b"\r")
        ui.tap("Save", last=True)
        preset = json.loads(path.read_bytes())
        assert preset["nodes"][1]["task"] == {"use": "shell_preset"}
        assert preset["definitions"]["shell_preset"] == preset["nodes"][0]["task"]
        ui.send(b"e")
        ui.tap("Detach and edit")
        ui.tap("Command")
        ui.tap("Clear")
        ui.send(b"\x1b[200~printf custom\x1b[201~")
        ui.tap("Apply")
        ui.send(b"r")
        ui.wait_for("Run complete")
        ui.send(b"i")
        ui.find("custom")
        ui.send(b"\x1b")
        ui.send(b"s")
        changed = json.loads(path.read_bytes())
        assert changed["definitions"] == preset["definitions"]
        assert changed["nodes"][1]["task"]["command"] == "printf custom"
        assert changed["nodes"][1]["position"] == preset["nodes"][1]["position"]
        for key in b"zzs":
            ui.send(bytes([key]))
        assert json.loads(path.read_bytes()) == preset
    print("PASS preset creation, instance editing and undo")


def reuse(binary, root):
    path = root / "reuse.json"
    path.write_bytes((ROOT / "examples/local.json").read_bytes())
    with Screen([binary, "edit", path], root) as ui:
        ui.send(b"s")
        before = json.loads(path.read_bytes())
        for _ in range(3):
            ui.send(b"\t")
        ui.tap("Menu")
        ui.tap("Make reusable subgraph")
        ui.find("Package → combine")
        ui.find("✓  count")
        ui.find("○  start")
        ui.tap("start")
        ui.find("✓  start")
        ui.tap("start")
        ui.tap("Name and save")
        ui.tap("Apply")
        ui.send(b"s")
        saved = json.loads(path.read_bytes())
        pkg = saved["definitions"].pop("combine_flow")
        assert saved == before
        assert pkg["inputs"] == {"start": "text"} and pkg["output"] == "combine.out"
        ui.send(b"a")
        ui.tap("Use combine_flow")
        ui.send(b"\r")
        ui.send(b"v")
        ui.find("unconnected")
        ui.send(b"\t")
        ui.send(b"w")
        ui.tap("combine_flow.start")
        ui.send(b"i")
        ui.find("PACKAGE · combine_flow")
        ui.find("tr '[:lower:]'")
        ui.send(b"\x1b")
        ui.send(b"s")
    result = subprocess.run(
        [binary, "run", path, "--json"],
        cwd=root,
        check=True,
        capture_output=True,
        timeout=10,
    )
    report = json.loads(result.stdout)
    sink = report["outputs"]["combine_flow"]
    assert sink == "combine_flow/combine"
    assert report["nodes"][sink]["output"] == report["nodes"]["combine"]["output"]
    print(
        "PASS touch packaging, original positions preserved, nested inspection and reused shell outputs"
    )


def pipe(root, source, command, timeout_ms, sink):
    path = root / f"{source}.json"
    path.write_text(
        json.dumps(
            {
                "version": 1,
                "nodes": [
                    {
                        "id": source,
                        "task": {
                            "kind": "shell",
                            "command": command,
                            "timeout_ms": timeout_ms,
                        },
                    },
                    {
                        "id": "sink",
                        "task": {
                            "kind": "shell",
                            "inputs": {"value": "text"},
                            "command": sink,
                        },
                    },
                ],
                "edges": [{"from": f"{source}.out", "to": "sink.value"}],
            }
        )
    )
    return path


def delayed_observer(binary, root):
    # Publication needs a timely observed exit, even when both pipes closed.
    path = pipe(
        root,
        "slow",
        "printf plausible; exec 1>&- 2>&-; sleep 0.05; touch closed; sleep 0.45",
        350,
        "touch consumed",
    )
    proc = subprocess.Popen(
        [binary, "run", path, "--json"], cwd=root, stdout=subprocess.PIPE
    )
    try:
        deadline = monotonic() + 5
        while not (root / "closed").exists():
            assert proc.poll() is None and monotonic() < deadline
            sleep(0.003)
        proc.send_signal(signal.SIGSTOP)
        sleep(0.6)
    finally:
        proc.send_signal(signal.SIGCONT)
        raw, _ = proc.communicate(timeout=5)
    report = json.loads(raw)
    assert "timed out" in report["nodes"]["slow"]["error"], report
    assert report["nodes"]["sink"]["status"] == "blocked"
    assert not (root / "consumed").exists()
    print("PASS an exit first observed after the deadline cannot publish a result")


def cancel(binary, root):
    path = pipe(
        root,
        "live",
        "echo $$ > live.pid; echo value-$$; echo log-$$ >&2; exec sleep 10",
        15000,
        "touch must_not_run",
    )
    pidfile = root / "live.pid"

    def verify_reaped(pid):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return
        raise AssertionError(f"live child {pid}")

    with Screen([binary, "edit", "--text", path], root) as ui:
        ui.send(b"r")
        ui.wait_for("LIVE OUTPUT", timeout=4)
        pid = int(pidfile.read_text())
        ui.wait_for(f"log-{pid}", timeout=4)
        assert f"value-{pid}" in ui.text() and "DIAGNOSTICS" in ui.text()
        ui.send(b"\x03")
        ui.wait_for("Run cancelled", timeout=4)
        verify_reaped(pid)
    pidfile.unlink()
    with subprocess.Popen(
        [binary, "run", path, "--json"], cwd=root, stdout=subprocess.PIPE
    ) as proc:
        deadline = monotonic() + 4
        while not pidfile.exists() or not pidfile.stat().st_size:
            assert proc.poll() is None and monotonic() < deadline
            sleep(0.005)
        pid = int(pidfile.read_text())
        proc.send_signal(signal.SIGINT)
        raw, _ = proc.communicate(timeout=4)
        assert proc.returncode == 130
    verify_reaped(pid)
    report = json.loads(raw)
    assert not report["success"]
    assert report["nodes"]["live"]["status"] == "cancelled"
    assert "output" not in report["nodes"]["live"]
    assert report["nodes"]["sink"]["status"] == "blocked"
    assert report["nodes"]["sink"]["error"] == "live cancelled"
    assert not (root / "must_not_run").exists()
    print(
        "PASS in-flight output and diagnostics, editor Ctrl+C, CLI SIGINT and child reaping"
    )


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Python assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, default=ROOT / "target/debug/weave")
    binary = parser.parse_args().weave.resolve(strict=True)
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        os.environ["WEAVE_STATE_DIR"] = str(root / "state")
        exercise(binary, root)
        gestures(binary, root)
        edit_wires_and_copy(binary, root)
        wire_variables(binary, root)
        native_nodes(binary, root)
        presets(binary, root)
        reuse(binary, root)
        delayed_observer(binary, root)
        cancel(binary, root)
