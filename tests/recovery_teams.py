"""Inspect failed package members and conditional retries on real PTYs."""

import argparse
import json
import tempfile
from pathlib import Path

from mcp_edit import EXAMPLES, PHONE
from mcp_handoff import cli, offline_env, visible_text
from mcp_operations import RECOVERY, client_for, tool
from recovery_path import ESC, close_panel, editor, header_target, saved_view


def shell(name, command, **inputs):
    return {"id": name, "task": {"kind": "shell", "command": command, "inputs": inputs}}


def failed_run(weave, cwd, graph, launches):
    env = offline_env(cwd)
    # Independent evidence of every child launch, including one that might
    # fail before writing a terminal record. Only shell builtins are used.
    for group in [graph, *graph.get("definitions", {}).values()]:
        for node in group["nodes"]:
            task = node["task"]
            if task.get("kind") == "shell":
                task["command"] = 'echo "$WEAVE_STEP_ID" >> launches; ' + task["command"]
    path = cwd / PHONE
    path.write_text(json.dumps(graph))
    cli(weave, cwd, env, "layout", PHONE)
    original = path.read_bytes()
    saved = cli(weave, cwd, env, "run", PHONE, "--json", code=1, structured=True)

    def unchanged():
        assert path.read_bytes() == original
        assert saved_view(weave, cwd, env, saved["run_id"]) == saved
        observed = (cwd / "launches").read_text().splitlines()
        assert sorted(observed) == sorted(launches), observed

    unchanged()
    return env, saved, unchanged


def inspect(screen, saved, tabs=0):
    screen.send(b"u")
    screen.find(saved["run_id"][-8:])
    screen.send(b"\r")
    screen.find(f"Run · failed · r{saved['revision']}")
    screen.send(b"i")
    for _ in range(tabs):
        screen.send(b"\t")


def narrow_review(screen):
    # Reassemble hard-wrapped occurrence paths without the sticky controls.
    rows = screen.screen.display[1:-3]
    body = list(rows)
    for _ in range(80):
        if any("Workflow" in row for row in rows):
            return "".join("".join(body).split())
        screen.send(b"\x1b[B")
        next_rows = screen.screen.display[1:-3]
        assert rows[1:] == next_rows[:-1], screen.text()
        body.append(next_rows[-1])
        rows = next_rows
    raise AssertionError(screen.text())


def check_package(weave, cwd, *, exhausted=False):
    # Both visible ends of a naively abbreviated path are identical.
    colors = ("blue", "red")
    ids = {c: f"analysis_{c}_output_for_sharing" for c in colors}
    paths = {c: f"box/team/{ids[c]}" for c in colors}
    pair = {
        "inputs": {}, "output": "join.out",
        "nodes": [
            *(shell(ids[c], f"echo {c}_error >&2; exit 1") for c in colors),
            shell("join", "printf joined", blue="text", red="text"),
        ],
        "edges": [{"from": ids[c] + ".out", "to": "join." + c} for c in colors],
    }
    wrapper = {
        "inputs": {}, "output": "team.out", "edges": [],
        "nodes": [{"id": "team", "task": {"use": "pair"}}],
    }
    if exhausted:
        # The last failure is the aggregate card's primary occurrence. It
        # has no budget left, but another member must stay reachable.
        pair["nodes"][1]["max_steps"] = 1
    graph = {
        "version": 1, "definitions": {"wrapper": wrapper, "pair": pair},
        "nodes": [
            {"id": "box", "task": {"use": "wrapper"}},
            shell("publish", "printf done", result="text"),
        ],
        "edges": [{"from": "box.out", "to": "publish.result"}],
    }
    env, saved, unchanged = failed_run(weave, cwd, graph, paths.values())
    assert saved["nodes"]["publish"]["status"] == "blocked", saved
    with editor(weave, cwd, env, 22, 9, kitty=False) as screen:
        inspect(screen, saved)
        if exhausted:
            screen.send(b"s")
            screen.find("Failed steps")
            screen.find("blue")
            assert "red" not in screen.text(), screen.text()
            screen.send(b"\r")
            screen.find("blue_error")
            screen.send(b"s")
            screen.find("Retry selected")
            close_panel(screen)
            unchanged()
            return
        for key, title, chosen, other in [
            (b"s", "Failed steps", "red", "blue"),
            (b"f", "Failed inputs", "blue", "red"),
        ]:
            if key == b"f":
                screen.send(b"\t")
                screen.find("publish / shell")
                screen.tap(header_target(screen, "Cause"))
            else:
                screen.send(key)
            screen.find(title)
            assert screen.find(chosen)[1] != screen.find(other)[1], screen.text()
            screen.tap(chosen)
            screen.find(f"{chosen}_error")
            assert paths[chosen] + "·failed" in "".join(screen.text().split()), screen.text()
            screen.send(b"s")
            screen.find("Retry selected")
            screen.find("Run 1 · 0 kept")
            screen.find("May repeat effects.")
            review = narrow_review(screen)
            assert "Run·" + paths[chosen] in review, review
            assert "Stillfailed·" + paths[other] in review, review
            assert f"{chosen}_error" in review and f"{other}_error" not in review, review
            screen.send(ESC)
            screen.find(f"{chosen}_error")
            screen.send(ESC)
            screen.find("publish / shell" if key == b"f" else "box / wrapper")
            # The unpinned card has the same title as the pinned inspector.
            # Reopening the chooser proves Back cleared the occurrence.
            screen.send(key)
            screen.find(title)
            screen.send(ESC)
        screen.send(ESC)
    unchanged()


def check_exhausted(weave, cwd):
    check_package(weave, cwd, exhausted=True)


def check_branch(weave, cwd):
    graph = {
        "version": 1,
        "nodes": [
            {"id": "flag", "task": {"kind": "json_input", "value": {"yes": True}}},
            {"id": "gate", "task": {"kind": "decision", "mode": "if", "pointer": "/yes"}},
            shell("yes", "exit 1", x="json"),
            shell("no", "printf inactive", x="json"),
            shell("out", "printf done", result="text"),
        ],
        "edges": [
            {"from": "flag.out", "to": "gate.in"},
            {"from": "gate.true", "to": "yes.x"},
            {"from": "gate.false", "to": "no.x"},
            {"from": "yes.out", "to": "out.result"},
        ],
    }
    env, saved, unchanged = failed_run(weave, cwd, graph, ["yes"])
    assert saved["nodes"]["no"]["status"] == "skipped", saved
    with editor(weave, cwd, env, 38, 20, kitty=False) as screen:
        inspect(screen, saved, tabs=4)
        screen.send(b"f")
        screen.send(b"s")
        screen.find("Skipped · no")
        assert "Stop pending" not in screen.text(), screen.text()
        close_panel(screen)
    unchanged()


def check_loop(weave, cwd):
    graph = json.loads((EXAMPLES / "loop.json").read_bytes())
    # The first pass must finish. Subsequent passes could all be skipped.
    graph["nodes"][2]["task"]["command"] = 'test "$WEAVE_ATTEMPT" != 1 && printf pass'
    graph["nodes"][3]["task"]["command"] = """printf '{"approved":true}'"""
    env, saved, unchanged = failed_run(weave, cwd, graph, ["generate/@1"])
    plan = cli(
        weave, cwd, env, "retry", saved["run_id"], "--from", "generate/@1",
        "--revision", str(saved["revision"]), "--dry-run", "--json", structured=True,
    )
    conditional = plan["conditional"]
    assert isinstance(conditional, list) and set(conditional) < set(plan["execute"]), plan
    assert {"round/@2", "generate/@3", "review/@4"} <= set(conditional), plan
    assert "generate/@1" in plan["execute"] and "generate/@1" not in conditional, plan
    with client_for(weave, cwd, Path(env["WEAVE_STATE_DIR"]), history=True) as client:
        client.discover()
        view = tool(client, RECOVERY, {
            "run_id": saved["run_id"], "revision": saved["revision"],
            "action": "retry", "from": "generate/@1",
        })
        for name in ("conditional", "execute", "kept", "skipped", "blocked"):
            assert view[name] == plan[name], (name, view)
    unchanged()
    with editor(weave, cwd, env, 124, 35, kitty=True) as screen:
        inspect(screen, saved, tabs=5)
        screen.send(b"f")
        screen.find("generate/@1 · failed")
        screen.send(b"s")
        screen.find(f"May run {len(plan['execute'])} · {len(plan['kept'])} kept")
        text = visible_text(screen)
        assert "Conditional · " + ", ".join(conditional) in text, screen.text()
        close_panel(screen)
    unchanged()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve()
    with tempfile.TemporaryDirectory(prefix="weave-recovery-teams-") as directory:
        for check in (check_package, check_exhausted, check_branch, check_loop):
            cwd = Path(directory) / check.__name__
            cwd.mkdir()
            check(weave, cwd)
    print("PASS exact package retries and conditional recovery previews")


if __name__ == "__main__":
    main()
