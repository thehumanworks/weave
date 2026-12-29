"""Build and run branching workflows on phone and desktop PTYs, entirely offline."""

import argparse
import json
import sys
from functools import cache
from pathlib import Path

import flow_cli as flow
from acceptance import Screen
from browser_ui import choose, keys


class Editor(Screen):
    """Keep the real terminal bytes, pacing input for playback without sleeps."""

    cast_dir = None

    def __init__(self, phone=False, cast=None):
        size = (38, 20) if phone else (124, 35)
        self.events = []
        self.elapsed = 0
        self.cast = self.cast_dir / f"{cast}.cast" if self.cast_dir and cast else None
        super().__init__([flow.EXE, "edit", "--text", flow.FILE], Path.cwd(), flow.ENV, *size)

    def frame(self, deadline=None):
        super().frame(deadline)
        if self.cast and "RUNNING" in self.screen.display[0]:
            self.elapsed += 0.25

    def read_chunk(self):
        chunk = super().read_chunk()
        if self.cast:
            self.events.append((self.elapsed, "o", chunk))
        return chunk

    def send(self, data):
        if self.cast:
            self.elapsed += 0.08 if data.startswith(b"\x1b[<") else 0.24
            self.events.append((self.elapsed, "i", data))
        super().send(data)

    def close(self):
        if self.cast:
            self.elapsed += 1.5
            self.events.append((self.elapsed, "i", b"q"))
        super().close()
        if not self.cast:
            return
        from asciinema.asciicast.v2 import writer

        assert not self.cast.exists(), self.cast
        data = b"".join(chunk for _, _, chunk in self.events)
        for forbidden in (
            b"/Users/", b"/home/", b"/tmp/", b"/nix/", b"/var/", b"Bearer ", b"127.0.0.1",
            b"sk-", flow.KEY.encode(), str(Path.cwd()).encode(), sys.executable.encode()
        ):
            assert forbidden not in data, "private data in recording"
        metadata = {"title": f"Weave · {self.cast.stem} (synthetic, offline)",
                    "duration": round(self.elapsed, 3), "env": {"TERM": "xterm-256color"}}
        with writer(str(self.cast), metadata=metadata,
                    width=self.screen.columns, height=self.screen.lines) as cast:
            for timestamp, kind, chunk in self.events:
                (cast.write_stdout if kind == "o" else cast.write_stdin)(timestamp, chunk)
        assert "\ufffd" not in self.cast.read_text()
        print("PASS recorded", self.cast.name)


def saved():
    (summary,) = flow.cli("runs", flow.FILE)
    run = summary["run_id"]
    assert flow.cli("show", run, "--workflow") == json.loads(flow.FILE.read_bytes())
    return flow.cli("show", run)


def inspect_saved(name, status, selection, cast=None):
    with Editor(phone=True, cast=cast) as ui:
        ui.tap("Find", last=True)
        choose(ui, name)
        ui.tap("Menu", last=True)
        choose(ui, "Runs")
        choose(ui, status)
        if selection == "max_iterations":
            ui.find("Limit")
            assert "Retry failed" not in "\n".join(ui.screen.display)
        choose(ui, "Inspect results")
        ui.find(selection)
        ui.elapsed += 2.5
        ui.tap("Back", last=True)


def add(ui, *labels):
    ui.tap("Add", last=True)
    for label in labels:
        choose(ui, label)
    ui.tap("Place", last=True)


def field(ui, label, value):
    ui.tap("Menu", last=True)
    choose(ui, "Edit node")
    choose(ui, label)
    ui.tap("Clear", last=True)
    ui.send(b"\x1b[200~" + value.encode() + b"\x1b[201~")
    ui.tap("Apply", last=True)


def wire(ui, *ports):
    ui.tap("Wire", last=True)
    for port in ports:
        choose(ui, port)


def extend(node, output):
    # An independent writer only knows the public document format.
    path = flow.FILE
    graph = json.loads(path.read_bytes())
    assert all("position" in n for n in graph["nodes"])
    assert "position" not in node
    graph["nodes"].append(node)
    graph["edges"].append({"from": output, "to": node["id"] + ".in"})
    path.write_text(json.dumps(graph))
    with Editor() as ui:
        keys(ui, "s")
        ui.find("Saved")
    reopened = json.loads(path.read_bytes())
    placed = reopened["nodes"][-1].pop("position")
    assert all(placed != n["position"] for n in graph["nodes"][:-1])
    assert reopened == graph


@cache
def loop_template():
    with Editor(phone=True, cast="phone-loop") as ui:
        add(ui, "Inputs", "JSON")
        field(ui, "JSON object", '{"draft":0}')
        add(ui, "Loop")
        field(ui, "Max rounds", "4")
        add(ui, "Shell")
        field(ui, "Rename node", "generate")
        field(ui, "Command", "generate")
        ui.tap("Menu", last=True)
        choose(ui, "Edit node")
        choose(ui, "Output → JSON")
        add(ui, "Pi")
        field(ui, "Prompt", "Approve draft 3.")
        field(ui, "JSON example", '{"approved":true,"draft":3}')
        field(ui, "Max steps", "3")
        add(ui, "Decision")
        field(ui, "If boolean", "approved")
        ui.tap("Find", last=True)
        choose(ui, "json_input")
        wire(ui, "loop.seed")
        wire(ui, "generate · new input")
        wire(ui, "pi · new input")
        wire(ui, "decision.in")
        wire(ui, "decision.false", "loop.again")
        ui.tap("Save", last=True)
        ui.find("Saved")
    graph = json.loads(flow.FILE.read_bytes())
    _, loop, _, pi, decision = graph["nodes"]
    assert loop["task"]["max_iterations"] == 4 and pi["max_steps"] == 3
    assert pi["task"]["output_example"] == {"approved": True, "draft": 3}
    assert decision["task"] == {"kind": "decision", "mode": "if", "pointer": "/approved"}
    extend(flow.node("publish", "json_output", path="published"), "decision.true")
    return flow.FILE.read_bytes()


def loop(exhaust):
    del flow.ENV["OPENAI_API_KEY"]
    flow.ENV["PATH"] = f"{Path.cwd()}:/usr/bin:/bin"
    # The generator consumes the prior review. The reviewer sees only the
    # resulting draft. Keep independent evidence of each child's actual stdin.
    for name, body in [
        ("generate", """
previous = json.load(sys.stdin)
Path(f"input-{i}").write_text(json.dumps(previous))
print(json.dumps({"draft": previous["draft"] + 1}))
"""),
        ("pi", """
prompt = sys.stdin.read()
Path(f"prompt-{i}").write_text(prompt)
draft = json.loads(prompt.split("Inputs (JSON):\\n")[1].splitlines()[0])["generate"]["draft"]
print(json.dumps({"approved": draft == 3 and not Path("reject").exists(), "draft": draft}))
"""),
    ]:
        script = Path(name)
        script.write_text(f"#!{sys.executable}\n" + """
import json, os, sys
from pathlib import Path
i = os.environ["WEAVE_STEP_ID"].split("@")[1]
assert "OPENAI_API_KEY" not in os.environ
""" + body)
        script.chmod(0o700)
    flow.FILE.write_bytes(loop_template())
    count = 2 if exhaust else 3
    with Editor(cast="limit" if exhaust else "loop") as ui:
        if exhaust:
            Path("reject").touch()
            keys(ui, "#2\r")
            replace(ui, "ee", "2")
            keys(ui, "s")
            ui.find("Saved")
        keys(ui, "#5\rr")
        ui.wait_for("decision/@2 limited" if exhaust else "Run complete", timeout=10)
        ui.elapsed += 1.1
        keys(ui, "i")
        ui.find(f"decision/@{count} · " + ("limited" if exhaust else "succeeded"))
        ui.find("decision/@1 · succeeded")
        ui.find("Selected false")
        ui.find("max_iterations" if exhaust else "Selected true")
        if not exhaust:
            ui.find("decision/@2 · succeeded")
            ui.find("decision/@4 · skipped")
        ui.elapsed += 3
        keys(ui, "\x1b")

    run = saved()
    inspect_saved("decision", run["status"], "max_iterations" if exhaust else "Selected true")
    assert run["success"] is not exhaust
    nodes = run["nodes"]
    previous = {"draft": 0}
    for i in range(1, count + 1):
        for name in ("loop", "generate", "pi", "decision"):
            step = nodes[f"{name}/@{i}"]
            assert step["attempt"] == 1
            limited = exhaust and i == count and name == "decision"
            assert step["status"] == ("limited" if limited else "succeeded")
        assert json.loads(nodes[f"loop/@{i}"]["output"]) == previous
        assert json.loads(Path(f"input-{i}").read_bytes()) == previous
        assert json.loads(nodes[f"generate/@{i}"]["output"]) == {"draft": i}
        prompt = Path(f"prompt-{i}").read_text()
        assert prompt.startswith("Approve draft 3.")
        inputs = json.loads(prompt.split("Inputs (JSON):\n")[1].splitlines()[0])
        assert inputs == {"generate": {"draft": i}}
        schema = json.loads(prompt.splitlines()[-1])
        assert schema["properties"]["approved"]["type"] == "boolean"
        previous = {"approved": i == 3, "draft": i}
        assert json.loads(nodes[f"pi/@{i}"]["output"]) == previous
        decision = nodes[f"decision/@{i}"]
        if decision["status"] == "succeeded":
            assert decision["output"] == nodes[f"pi/@{i}"]["output"]
        trace = decision["decision"]
        assert trace["model"] is None and trace["selected"] == ["true" if i == 3 else "false"]
    if exhaust:
        assert nodes["publish"]["status"] == "blocked" and not Path("published").exists()
        assert not Path("input-3").exists()
    else:
        assert nodes["decision/@4"]["status"] == "skipped"
        assert json.loads(Path("published").read_bytes()) == previous


def replace(ui, shortcut, text):
    keys(ui, shortcut + "\x15")
    if text:
        ui.send(b"\x1b[200~" + text.encode() + b"\x1b[201~")
    ui.send(b"\r")


@cache
def model_template():
    # Start with just the ticket and four reviewers. Build every route and
    # Join wire on the phone, then extend that exact draft with a publisher.
    flow.reviewers()
    ticket, route, *reviewers, bundle, publish = json.loads(flow.FILE.read_bytes())["nodes"]
    barrier = 'if test -n "$PAUSE"; then GATE="$WEAVE_STEP_ID" ' + flow.WAIT + 'fi; '
    for node in reviewers:
        node["task"]["command"] = barrier + node["task"]["command"]
    flow.workflow([ticket, *reviewers], [])
    with Editor(phone=True, cast="phone-route") as ui:
        add(ui, "Decision")
        field(ui, "Rename node", "route")
        keys(ui, "emeft")  # Switch If to a model, then accept text.
        for i, (arm, threshold) in enumerate(zip(route["task"]["arms"], [0.7, 0.9, 0.6, 0.8])):
            keys(ui, "ee")
            if i < 2:
                keys(ui, str(i + 1))
                replace(ui, "n", arm["name"])
            else:
                replace(ui, "a", arm["name"])
            replace(ui, "i", arm["id"])
            replace(ui, "e", arm["description"])
            replace(ui, "t", str(threshold))
            arm["threshold"] = threshold
            ui.tap("Back")
        add(ui, "Join")
        field(ui, "Rename node", "bundle")
        keys(ui, "#1\r")
        wire(ui, "route.in")
        for name in flow.ARMS:
            keys(ui, "#6\r")
            wire(ui, "route." + name, name + ".in")
            wire(ui, "bundle · new input")
        ui.tap("Save", last=True)
        ui.find("Saved")
    graph = json.loads(flow.FILE.read_bytes())
    assert graph["nodes"][-2]["task"]["arms"] == route["task"]["arms"]
    assert graph["nodes"][-1]["task"] == bundle["task"]
    extend(publish, "bundle.out")
    return flow.FILE.read_bytes()


def model(scores, top_k, expected, first=None):
    flow.FILE.write_bytes(model_template())
    flow.ENV["PATH"] = "/usr/bin:/bin"
    if first:
        flow.ENV["PAUSE"] = "1"
    record = first == "tax"
    with flow.replay(flow.answer(scores)), Editor(cast="route" if record else None) as ui:
        keys(ui, "#6\r")
        replace(ui, "eK", str(top_k) if top_k else "")
        keys(ui, "s")
        ui.find("Saved")
        if first:
            last = next(name for name in expected if name != first)
            with flow.gate_socket(first) as a, flow.gate_socket(last) as b:
                keys(ui, "r")
                # Neither reviewer can exit before the other starts.
                with a.accept()[0] as one, b.accept()[0] as two:
                    one.sendall(b"+")
                    nodes = flow.wait_for(first, "succeeded")
                    assert nodes[last]["status"] == "running"
                    assert nodes["bundle"]["status"] == "pending"
                    assert not Path("published").exists()
                    two.sendall(b"+")
        else:
            keys(ui, "r")
        ui.wait_for("Run complete", timeout=10)
        ui.elapsed += 1.1
        keys(ui, "i")
        selection = "Selected " + (", ".join(expected) or "none")
        ui.find(selection)
        run = saved()
        flow.routed(run, scores, expected)
        for name, score in zip(flow.ARMS, scores):
            reason = run["nodes"]["route"]["decision"]["reasons"][name]
            ui.find(f"{name} {score} · {reason}")
        ui.elapsed += 3
        keys(ui, "\t")
        if expected:
            for reviewer in expected:
                ui.find(f"reviewed by {reviewer}")
        else:
            ui.find("skipped")
        ui.elapsed += 2
        keys(ui, "\x1b")

    inspect_saved("route", run["status"], selection, "phone-results" if record else None)


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Python assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    parser.add_argument("--transport", type=Path)
    parser.add_argument("--cast-dir", type=Path, help="New asciinema v2 recordings (requires asciinema 2.4)")
    args = parser.parse_args()
    if args.cast_dir:
        Editor.cast_dir = args.cast_dir.resolve()
        Editor.cast_dir.mkdir(parents=True, exist_ok=True)
    flow.cases(args.weave.resolve(strict=True), [(loop, False), (loop, True)])
    if args.transport:
        flow.cases(flow.checked_transport(args.transport), [
            (model, [0.1] * 4, None, []),
            (model, [0.1, 0.9, 0.1, 0.1], None, ["legal"]),
            (model, flow.SCORES, 1, ["legal"]),
            (model, flow.SCORES, 2, ["tax", "legal"], "tax"),
            (model, flow.SCORES, 2, ["tax", "legal"], "legal"),
            (model, flow.SCORES, None, ["tax", "legal", "audit"]),
        ])
