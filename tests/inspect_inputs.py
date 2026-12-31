"""Saved inputs come from the selected occurrence. Never copy inactive arms."""

import argparse
import base64
import json
import re
import shutil
import tempfile
from pathlib import Path

from acceptance import Screen
from graphics import Graphics
from mcp_edit import EXAMPLES, PHONE
from mcp_handoff import CLAUDE, CODEX, cli, receipts
from mcp_stdio import StdioClient, isolated_env, tool_payload
from recovery_path import ESC, failed_review, open_blocked


class Clipboard(Screen):
    """Capture SSH terminal clipboard writes in the private PTY."""

    copied = None

    def decode(self, frame):
        def capture(match):
            self.copied = base64.b64decode(match[1], validate=True)
            return b""

        return re.sub(rb"\x1b\]52;c;([^\x07]*)\x07", capture, frame)


class Kitty(Graphics, Clipboard):
    def decode(self, frame):
        return Clipboard.decode(self, Graphics.decode(self, frame))


def editor(weave, cwd, env, cols=38, rows=20, *, kitty=False, mobile=False):
    flags = [*([] if kitty else ["--text"]), *(["--mobile"] if mobile else [])]
    return (Kitty if kitty else Clipboard)(
        [weave, "edit", *flags, PHONE], cwd,
        {**env, "SSH_TTY": "/dev/test"}, cols=cols, rows=rows,
    )


def open_inputs(screen, saved, tabs):
    screen.send(b"u")
    screen.find(saved["run_id"][-8:])
    screen.send(b"\r")
    screen.find(f"r{saved['revision']}")
    screen.send(b"i")
    for _ in range(tabs):
        screen.send(b"\t")


def run(weave, cwd, graph):
    env = {**isolated_env(cwd), "TERM": "xterm-256color"}
    (cwd / PHONE).write_text(json.dumps(graph))
    saved = cli(weave, cwd, env, "run", PHONE, "--json", structured=True)
    return env, saved


def view(weave, cwd, env, saved, step):
    result = cli(
        weave, cwd, env, "show", saved["run_id"], "--inputs", step, "--json",
        structured=True,
    )
    assert result["run_id"] == saved["run_id"] and result["step"] == step
    assert result["revision"] == saved["revision"]
    assert result["status"] == saved["nodes"][step]["status"]
    assert result["attempt"] == saved["nodes"][step]["attempt"]
    return result


def check_inactive(weave, cwd):
    graph = {
        "version": 1,
        "nodes": [
            {"id": "fact", "task": {"kind": "json_input", "value": {"ok": False}}},
            {"id": "route", "task": {"kind": "decision", "mode": "if", "pointer": "/ok"}},
            {"id": "dead", "task": {"kind": "shell", "command": "touch wrong", "inputs": {"x": "json"}}},
            {"id": "right", "task": {"kind": "json_output"}},
        ],
        "edges": [
            {"from": "fact.out", "to": "route.in"},
            {"from": "route.true", "to": "dead.x"},
            {"from": "route.false", "to": "right.in"},
        ],
    }
    env, saved = run(weave, cwd, graph)
    assert saved["nodes"]["dead"]["status"] == "skipped"
    with editor(weave, cwd, env) as screen:
        open_inputs(screen, saved, 2)
        screen.find("skipped")
        screen.send(b"C")
        assert "Input x" not in screen.text(), screen.text()
        assert screen.copied is None
        screen.send(ESC)
        screen.send(b"b")
        screen.find("Saved inputs")
        screen.find("inactive")
        screen.send(b"\r")
        screen.find("route.true")
        screen.find("inactive")
        screen.send(b"c")
        assert screen.copied is None and "false" not in screen.text(), screen.text()
        for _ in range(3):
            screen.send(ESC)
    dead = view(weave, cwd, env, saved, "dead")["inputs"]["x"]
    assert dead["status"] == "inactive" and "value" not in dead, dead
    assert dead["source"] == "route" and dead["output"] == "true"
    right = view(weave, cwd, env, saved, "right")["inputs"]["in"]
    assert right["type"] == "json" and right["output"] == "false"
    assert right["value"] == saved["nodes"]["route"]["output"]
    assert right["bytes"] == len(right["value"].encode())
    assert not (cwd / "wrong").exists()


def check_review(weave, cwd):
    env, saved = failed_review(weave, cwd)
    first = receipts(cwd)
    with editor(weave, cwd, env, 22, 9) as screen:
        open_blocked(screen, saved)
        screen.tap("More", last=True)
        screen.tap("Saved inputs")
        screen.find("claude")
        screen.find("codex")
        screen.tap("claude")
        screen.find("claude.out")
        screen.tap("Copy", last=True)
        assert screen.copied == CLAUDE.encode(), screen.copied
        screen.tap("Back", last=True)
        screen.tap("codex")
        screen.find("failed")
        screen.copied = None
        screen.send(b"c")
        assert screen.copied is None
        for _ in range(2):
            screen.send(ESC)
        screen.find("Cause")
        screen.send(ESC)
    pi = view(weave, cwd, env, saved, "pi")
    assert pi["status"] == "blocked"
    assert pi["blocked_by"] == ["codex"]
    assert pi["inputs"]["claude"]["value"] == CLAUDE
    assert pi["inputs"]["codex"]["status"] == "failed"
    assert "value" not in pi["inputs"]["codex"]
    assert first == receipts(cwd)
    retried = cli(weave, cwd, env, "retry", saved["run_id"], "--from", "codex", "--json", structured=True)
    pi = view(weave, cwd, env, retried, "pi")
    inputs = pi["inputs"]
    assert "blocked_by" not in pi
    assert inputs["claude"]["value"] == CLAUDE and inputs["claude"]["source_attempt"] == 1
    assert inputs["codex"]["value"] == CODEX and inputs["codex"]["source_attempt"] == 2
    assert set(receipts(cwd)) - set(first) == {"codex-2", "pi-1"}
    assert first.items() <= receipts(cwd).items()


def check_rounds(weave, cwd):
    env, saved = run(weave, cwd, json.loads((EXAMPLES / "loop.json").read_bytes()))
    def inputs(step):
        return view(weave, cwd, env, saved, step)["inputs"]

    assert inputs("round/@1").keys() == {"seed"}
    feedback = inputs("round/@2")
    assert feedback.keys() == {"again"}
    assert feedback["again"]["source"] == "decide/@1"
    assert feedback["again"]["output"] == "false"
    assert feedback["again"]["value"] == saved["nodes"]["decide/@1"]["output"]
    publish = inputs("publish")["in"]
    assert publish["source"] == "decide/@3" and publish["output"] == "true", publish
    assert publish["value"] == saved["nodes"]["decide/@3"]["output"]
    assert "value" not in inputs("round/@4")["again"]
    with editor(weave, cwd, env, 124, 35, kitty=True) as screen:
        open_inputs(screen, saved, 1)
        screen.send(b"C")
        screen.find("Input round/@2.again ← decide/@1.false")
        assert "round/@1.again" not in screen.text() and "round/@2.seed" not in screen.text()
        screen.tap("Input round/@2")
        assert screen.copied == feedback["again"]["value"].encode()
        screen.send(ESC)
    error = cli(weave, cwd, env, "show", saved["run_id"], "--inputs", "round",
                "--json", code=2, structured=True)
    assert "expanded" in error["error"].lower() and "approved" not in str(error)
    env, saved = run(weave, cwd, json.loads((EXAMPLES / "repeat.json").read_bytes()))
    initial = inputs("draft/@1")["loop"]
    assert initial["status"] == "initial" and initial["value"] == ""
    assert initial["bytes"] == 0 and "source" not in initial
    second = inputs("draft/@2")["loop"]
    assert second["source"] == "review/@1" and second["value"] == "DRAFT\n"
    with editor(weave, cwd, env, 38, 20, mobile=True) as screen:
        open_inputs(screen, saved, 0)
        screen.send(b"b")
        screen.tap("draft/@2.loop")
        screen.find("review/@1.out")
        screen.find(r'"DRAFT\n"')
        screen.send(b"c")
        assert screen.copied == b"DRAFT\n"
        for _ in range(3):
            screen.send(ESC)

    graph = json.loads((EXAMPLES / "repeat.json").read_bytes())
    graph["nodes"][0]["task"]["inputs"] = {"Gate": "text"}
    graph["loops"][0]["feedback"] = "draft.Gate"
    env, saved = run(weave, cwd, graph)
    with editor(weave, cwd, env) as screen:
        open_inputs(screen, saved, 0)
        screen.send(b"b")
        assert screen.find("draft/@3.Gate")[1] != screen.find("draft/@3.[gate]")[1]
        screen.tap("draft/@3.[gate]")
        screen.find("Control only")
        assert screen.copied is None
        for _ in range(3):
            screen.send(ESC)


def check_package(weave, cwd):
    graph = json.loads((EXAMPLES / "local.json").read_bytes())
    env, saved = run(weave, cwd, graph)
    inner = view(weave, cwd, env, saved, "heading/prefix")
    assert inner["inputs"]["in"]["source"] == "heading/upper"
    assert inner["inputs"]["in"]["value"] == "STAGED CHANGES\n"
    assert inner["gates"][0]["source"] == "start" and "value" not in inner["gates"][0]
    outer = view(weave, cwd, env, saved, "combine")
    assert outer["inputs"]["heading"]["source"] == "heading/prefix"
    assert outer["inputs"]["words"]["type"] == "json"
    # Inspect an archive after both the workflow and the original input vanish.
    graph = json.loads((EXAMPLES / "files.json").read_bytes())
    source = cwd / "fixture.png"
    shutil.copyfile(EXAMPLES.parent / "docs/images/review.png", source)
    graph["nodes"][0]["task"]["path"] = source.name
    env, saved = run(weave, cwd, graph)
    size = source.stat().st_size
    source.unlink()
    (cwd / PHONE).unlink()
    original = view(weave, cwd, env, saved, "pass")["inputs"]["original"]
    assert original["bytes"] == size and original["type"] == "image"
    assert "value" not in original and "fixture" not in str(original)


def check_control_gate(weave, cwd):
    # A counted region that starts at a decision depends on that step
    # completing, not on a fictitious 'out' port of that decision.
    graph = {
        "version": 1,
        "nodes": [
            {"id": "seed", "task": {"kind": "json_input", "value": {"ok": True}}},
            {"id": "route", "task": {"kind": "decision", "mode": "if", "pointer": "/ok"}},
            {"id": "end", "task": {"kind": "join", "inputs": {"accept": "json", "reject": "json"}}},
        ],
        "edges": [
            {"from": "seed.out", "to": "route.in"},
            {"from": "route.true", "to": "end.accept"},
            {"from": "route.false", "to": "end.reject"},
        ],
        "loops": [{"start": "route", "end": "end", "repeats": 1}],
    }
    env, saved = run(weave, cwd, graph)
    end = view(weave, cwd, env, saved, "end/@1")
    gate = end["gates"][0]
    assert gate["source"] == "route/@1" and "output" not in gate, gate
    assert end["inputs"]["accept"]["output"] == "true"
    assert end["inputs"]["reject"]["status"] == "inactive"
    with StdioClient(weave, cwd) as client:
        client.discover()
        plan = tool_payload(client.call_tool("weave_inspect", {"document": json.dumps(graph)}))
        step = next(s for s in plan["steps"] if s["id"] == "end/@1")
        assert step["gates"] == [{"sources": ["route/@1"]}], step
        assert step["inputs"]["accept"]["sources"] == ["route/@1.true"]


def check_exact(weave, cwd):
    text = "A\tB\n界β🧵\n\n"
    graph = {
        "version": 1,
        "nodes": [
            {"id": "src", "task": {"kind": "text_input", "value": text}},
            {"id": "out", "task": {"kind": "text_output"}},
        ],
        "edges": [{"from": "src.out", "to": "out.in"}],
    }
    env, saved = run(weave, cwd, graph)
    port = view(weave, cwd, env, saved, "out")["inputs"]["in"]
    assert port["value"] == text and port["bytes"] == len(text.encode())
    plain = cli(weave, cwd, env, "show", saved["run_id"], "--inputs", "out")
    assert r"A\tB\n" in plain and plain.endswith(r'\n\n"' + "\n"), plain
    for width, height, mobile in [(22, 9, True), (38, 20, True), (124, 35, False)]:
        for kitty in [False, True]:
            with editor(weave, cwd, env, width, height, mobile=mobile, kitty=kitty) as screen:
                open_inputs(screen, saved, 1)
                screen.send(b"b")
                screen.send(b"\r")
                screen.find("src.out")
                screen.find(r"A\tB\n")
                screen.resize(38, 20)
                if width != 38:
                    screen.frame()
                screen.find(r'\n\n"')
                assert "界β🧵" in screen.text(), screen.text()
                assert screen.copied is None
                screen.tap("Copy", last=True)
                assert screen.copied == text.encode()
                for _ in range(3):
                    screen.send(ESC)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    binary = parser.parse_args().weave.resolve(strict=True)
    with tempfile.TemporaryDirectory() as temp:
        for check in (check_inactive, check_review, check_rounds, check_package, check_control_gate, check_exact):
            work = Path(temp) / check.__name__
            work.mkdir()
            check(binary, work)
    print("PASS archived port binding, exact retained values and inactive arm")
