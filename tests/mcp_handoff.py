"""Follow a phone sketch through MCP, a desktop PTY and an offline retry."""

import argparse
import json
import shlex
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing
from pathlib import Path

from acceptance import Screen
from mcp_edit import EXAMPLES, PHONE, apply, call, patch_for, proposal, worksheet
from mcp_stdio import StdioClient, isolated_env, tool_payload

DIFF = "diff --git a/notes.txt b/notes.txt\n+β: '$HOME' $(/usr/bin/touch unexpected-effect)\n"
RESTAGED = "diff --git a/notes.txt b/notes.txt\n+This new change was not reviewed.\n"
CLAUDE = "Claude found 'β' and preserved $HOME.\n\n"
CODEX = "Codex verified the exact prior diff.\n"
PI = "1. Preserve both findings, with the saved diff as evidence.\n"
FAILURE = "Synthetic Codex failure before a result was committed"
INPUT_SEPARATOR = b"\n\nInputs (JSON):\n"

FAKE_TOOL = """\
import json
import os
import sys
from pathlib import Path

tool, *args = sys.argv[1:]
attempt = int(os.environ["WEAVE_ATTEMPT"])
run_id = os.environ["WEAVE_RUN_ID"]
assert os.environ["WEAVE_PHASE"] == "forward"
assert os.environ["WEAVE_STEP_ID"] == ("diff" if tool == "git" else tool)
assert "OPENAI_API_KEY" not in os.environ
stdin = sys.stdin.buffer.read().decode("utf-8")
with (Path("receipts") / f"{tool}-{attempt}.json").open("x", encoding="utf-8") as receipt:
    json.dump({"attempt": attempt, "run_id": run_id, "stdin": stdin}, receipt)
if tool == "git":
    assert args == ["diff", "--staged"] and not stdin
    sys.stdout.buffer.write(Path("staged.diff").read_bytes())
elif tool == "codex" and attempt == 1:
    sys.stderr.buffer.write(Path("failure.txt").read_bytes())
    sys.exit(17)
else:
    assert tool in ("claude", "codex", "pi")
    sys.stdout.buffer.write(Path(tool + ".out").read_bytes())
"""


def offline_env(cwd):
    bin_dir = cwd / "bin"
    bin_dir.mkdir()
    (cwd / "receipts").mkdir()
    fake = cwd / "fake_tool.py"
    fake.write_text(FAKE_TOOL, encoding="utf-8")
    for tool in ("git", "claude", "codex", "pi"):
        wrapper = bin_dir / tool
        argv = shlex.join([sys.executable, "-IB", str(fake), tool])
        wrapper.write_text('#!/bin/sh\nexec ' + argv + ' "$@"\n', encoding="utf-8")
        wrapper.chmod(0o700)
    for name, data in {
        "staged.diff": DIFF, "claude.out": CLAUDE, "codex.out": CODEX,
        "pi.out": PI, "failure.txt": FAILURE + "\n",
    }.items():
        (cwd / name).write_bytes(data.encode("utf-8"))
    return {**isolated_env(cwd), "PATH": str(bin_dir), "TERM": "xterm-256color"}


def cli(weave, cwd, env, *args, code=0, structured=False):
    result = subprocess.run(
        [weave, *args], cwd=cwd, env=env, check=False, capture_output=True, timeout=15,
    )
    assert result.returncode == code, result
    return json.loads(result.stdout) if structured else result.stdout.decode("utf-8")


def edit_handoff(weave, cwd, env):
    selected = cwd / PHONE
    shutil.copyfile(EXAMPLES / PHONE, selected)
    phone = json.loads(selected.read_bytes())
    review = json.loads((EXAMPLES / "review.json").read_bytes())
    patch = patch_for(phone, review)
    with StdioClient(weave, cwd, env, args=("--file", PHONE, "--allow-edit")) as client:
        client.discover()
        original = worksheet(client)["base"]
        stale = proposal(client, original, patch)
        cli(weave, cwd, env, "approve", stale, "--yes")

        # A human moves and saves a real card while the assistant's first
        # proposal is waiting for application.
        with Screen([weave, "edit", "--text", selected], cwd, env, cols=90, rows=24) as editor:
            x, y = editor.find("git diff")
            editor.drag((x + 5, y), (x + 9, y + 1))
            editor.send(b"s")
            editor.wait_for("Saved")
        operator_save = selected.read_bytes()
        moved = json.loads(operator_save)
        assert moved["nodes"][0]["position"] != phone["nodes"][0]["position"], moved
        assert moved["edges"] == phone["edges"], moved
        apply(client, stale, error=True, code="stale_base")
        assert selected.read_bytes() == operator_save
        fresh = worksheet(client)["base"]
        assert fresh != original
        rebased = proposal(client, fresh, patch)
        assert rebased != stale
        cli(weave, cwd, env, "approve", rebased, "--yes")
        applied = apply(client, rebased)
        assert applied["applied"] and applied["base"] != fresh, applied

    updated = selected.read_bytes()
    graph = json.loads(updated)
    assert graph["nodes"][:2] == moved["nodes"], graph
    assert graph["edges"] == review["edges"], graph
    assert all("position" in node for node in graph["nodes"]), graph
    with Screen([weave, "edit", "--text", selected], cwd, env) as desktop:
        for name in ("diff", "claude", "codex", "pi"):
            desktop.find(name)
        desktop.send(b"s")
        desktop.wait_for("Saved")
    assert selected.read_bytes() == updated
    assert not list((cwd / "receipts").iterdir()), "Editing launched workflow commands"
    return graph


def receipts(cwd):
    return {
        path.stem: json.loads(path.read_bytes())
        for path in (cwd / "receipts").glob("*.json")
    }


def execute(client, identifier, *, failed):
    result = client.call_tool("weave_execute", {"proposal": identifier})
    assert result.get("isError", False) is failed, result
    return tool_payload(result)


def timeline_view(view):
    return view["run_id"], view["revision"], view["status"]


def check_summary(client, weave, cwd, env, view, expected):
    run_id, revision, status = timeline_view(view)
    assert run_id and type(revision) is int and revision > 0, view
    assert status == expected, view
    shown = call(client, "weave_run", {"run_id": run_id})
    summaries = call(client, "weave_runs")["runs"]
    assert timeline_view(shown) == timeline_view(view), shown
    assert [timeline_view(row) for row in summaries] == [timeline_view(view)], summaries
    steps = {step["id"]: step for step in view["steps"]}
    assert {step["id"]: step for step in shown["steps"]} == steps, shown

    local = cli(weave, cwd, env, "show", run_id, "--json", structured=True)
    assert timeline_view(local) == timeline_view(view), local
    local_runs = cli(weave, cwd, env, "runs", PHONE, "--json", structured=True)
    assert [timeline_view(row) for row in local_runs] == [timeline_view(view)], local_runs
    assert {
        name: (step["status"], step["attempt"]) for name, step in steps.items()
    } == {
        name: (step["status"], step["attempt"]) for name, step in local["nodes"].items()
    }, (steps, local)
    assert steps["pi"]["inputs"] == {
        "claude": {"type": "text", "sources": ["claude.out"]},
        "codex": {"type": "text", "sources": ["codex.out"]},
    }, steps["pi"]
    return local, steps


def visible_text(screen):
    # Phone widths wrap a named source or a retained branch onto another row.
    return " ".join(screen.text().split())


def see_across_pages(screen, *labels, page_button=None):
    pending = set(labels)
    for _ in range(10):
        visible = visible_text(screen)
        pending = {label for label in pending if label not in visible}
        if not pending:
            return
        if page_button is None:
            screen.send(b"\x1b[6~")  # Page Down
        else:
            screen.tap(page_button, last=True)
    assert not pending, (pending, screen.text())


def open_saved_run(screen, run_id, revision, status, *, touch=False):
    if touch:
        screen.tap("Menu", last=True)
        screen.tap("Runs & recovery")
    else:
        screen.send(b"u")
    screen.find("Saved runs")
    screen.find(run_id[-8:])
    if touch:
        screen.tap(status)
    else:
        screen.send(b"\r")
    screen.find(f"Run · {status} · r{revision}")


def check_failure_view(weave, cwd, env, saved, steps, retry):
    run_id, revision, status = timeline_view(saved)
    archived = cli(weave, cwd, env, "show", run_id, "--workflow", structured=True)
    pi_sources = {
        edge["to"].removeprefix("pi."): edge["from"]
        for edge in archived["edges"]
        if edge["to"].startswith("pi.")
    }
    inputs = steps["pi"]["inputs"]
    assert pi_sources == {port: entry["sources"][0] for port, entry in inputs.items()}
    provenance = [
        f"{port} ← {source} ({inputs[port]['type'].title()})"
        for port, source in pi_sources.items()
    ]
    blocked = f"{steps['pi']['blocked_by'][0]} failed"
    assert saved["nodes"]["pi"]["error"] == blocked
    command = [weave, "edit", "--text", cwd / PHONE]
    for cols, rows in ((124, 35), (38, 20), (22, 9)):
        with Screen(command, cwd, env, cols=cols, rows=rows) as screen:
            touch = cols < 42
            if cols == 22:
                screen.tap("Flow")
                for _ in range(3):
                    screen.tap("↓", last=True)
            elif touch:
                screen.tap("Find", last=True)
                screen.tap("pi")
            open_saved_run(screen, run_id, revision, status, touch=touch)
            if touch:
                screen.tap("Inspect results")
            else:
                screen.send(b"i")
                for _ in range(3):
                    screen.send(b"\t")
            visible = visible_text(screen)
            assert "pi / pi blocked" in visible and blocked in visible, screen.text()
            inspect_next = "↓" if cols == 22 else "Down" if touch else None
            see_across_pages(
                screen, f"Run {run_id}", f"Revision {revision}", *provenance,
                page_button=inspect_next,
            )

            if touch:
                screen.tap("Back", last=True)
                if cols == 22:
                    screen.tap("↑", last=True)
                else:
                    screen.tap("Find", last=True)
                    screen.tap("codex")
            else:
                screen.send(b"\x1b")
                screen.send(b"\x1b[Z")  # Select Codex, the previous card.
            open_saved_run(screen, run_id, revision, status, touch=touch)
            if touch:
                if "Retry selected" not in screen.text():
                    screen.tap("Next", last=True)
                screen.tap("Retry selected")
            else:
                screen.send(b"s")
            screen.find("Retry selected")
            screen.find(f"Run {len(retry['execute'])} · {len(retry['kept'])} kept")
            see_across_pages(
                screen, "From codex and downstream", "Kept · " + ", ".join(retry["kept"]),
                f"revision {revision}", page_button="Down" if touch else None,
            )
            # Cancel the preview. Only the MCP grant below applies it.
            if touch:
                screen.tap("Back", last=True)
            else:
                screen.send(b"\x1b")


def check_repaired_view(weave, cwd, env, saved, steps):
    with Screen([weave, "edit", "--text", cwd / PHONE], cwd, env) as screen:
        open_saved_run(screen, *timeline_view(saved))
        screen.send(b"i")
        for name in ("claude", "codex", "pi"):
            screen.send(b"\t")
            record = saved["nodes"][name]
            assert f"{name} / {name} {record['status']}" in visible_text(screen), screen.text()
            screen.find(f"Attempt {steps[name]['attempt']}")
            screen.find(record["output"].strip())
        screen.send(b"\x1b")


def check_journal(weave, cwd, env, view, graph):
    run_id, revision, status = timeline_view(view)
    exported = cli(weave, cwd, env, "show", run_id, "--workflow", structured=True)
    assert exported == graph, exported
    rendered = cli(weave, cwd, env, "show", run_id)
    assert run_id in rendered and PI.strip() in rendered, rendered
    cli_events = cli(weave, cwd, env, "show", run_id, "--history", "--json", structured=True)

    db = (Path(env["WEAVE_STATE_DIR"]) / "weave.sqlite3").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(db, uri=True)) as journal:
        assert journal.execute(
            "SELECT run_id, revision, status FROM runs"
        ).fetchall() == [(run_id, revision, status)]
        rows = journal.execute(
            """
            SELECT revision, action, phase, step, record FROM events
            WHERE run_id = ? ORDER BY revision, rowid
            """,
            (run_id,),
        ).fetchall()
    events = [
        {"revision": rev, "action": action, "phase": phase, "step": step, "record": json.loads(record)}
        for rev, action, phase, step, record in rows
    ]
    assert events == cli_events, (events, cli_events)
    completed = [
        (event["step"], event["record"]["attempt"], event["record"]["status"])
        for event in events
        if event["phase"] == "forward" and event["record"]["status"] in ("failed", "succeeded")
    ]
    assert len(completed) == 5 and set(completed) == {
        ("diff", 1, "succeeded"),
        ("claude", 1, "succeeded"),
        ("codex", 1, "failed"),
        ("codex", 2, "succeeded"),
        ("pi", 1, "succeeded"),
    }, completed


def check_receipts(cwd, run_id, graph):
    observed = receipts(cwd)
    expected_named = {
        "claude-1": {"diff": DIFF},
        "codex-1": {"diff": DIFF},
        "codex-2": {"diff": DIFF},
        "pi-1": {"claude": CLAUDE, "codex": CODEX},
    }
    assert set(observed) == {"git-1", *expected_named}, observed
    assert all(item["run_id"] == run_id for item in observed.values()), observed
    prompts = {node["id"]: node["task"]["prompt"] for node in graph["nodes"][1:]}
    for name, expected in expected_named.items():
        raw = observed[name]["stdin"].encode("utf-8")
        prompt, separator, data = raw.partition(INPUT_SEPARATOR)
        assert separator and prompt.decode("utf-8") == prompts[name.split("-")[0]], raw
        named = json.dumps(expected, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
        assert data == named.encode("utf-8"), raw
    assert not (cwd / "unexpected-effect").exists()


def run_and_retry(weave, cwd, env, graph):
    with StdioClient(weave, cwd, env, timeout=15, args=(
        "--file", PHONE, "--allow-edit", "--history", "--allow-run",
    )) as client:
        client.discover()
        start = call(client, "weave_preview_run", {"base": worksheet(client)["base"]})
        assert call(client, "weave_runs")["runs"] == []
        assert not receipts(cwd), "Preview launched workflow commands"
        call(client, "weave_execute", {"proposal": start["proposal"]}, error=True)
        assert not receipts(cwd), "An unapproved run launched workflow commands"
        cli(weave, cwd, env, "approve", start["proposal"], "--yes")
        failed = execute(client, start["proposal"], failed=True)
        old, blocked = check_summary(client, weave, cwd, env, failed, "failed")
        assert blocked["pi"]["blocked_by"] == ["codex"], blocked
        assert old["nodes"]["codex"]["stderr"] == FAILURE + "\n", old
        assert old["nodes"]["pi"]["status"] == "blocked" and old["nodes"]["pi"]["attempt"] == 0
        assert set(receipts(cwd)) == {"git-1", "claude-1", "codex-1"}

        # Change the staging fixture. Recovery must use the same saved diff and
        # the original Claude output without calling either successful step.
        (cwd / "staged.diff").write_bytes(RESTAGED.encode("utf-8"))
        run_id, revision, _ = timeline_view(failed)
        args = {"run_id": run_id, "revision": revision, "action": "retry", "from": "codex"}
        retry = call(client, "weave_preview_recovery", args)
        human = cli(weave, cwd, env, "retry", run_id, "--from", "codex", "--revision",
                    str(revision), "--dry-run", "--json", structured=True)
        for field in ("execute", "kept", "blocked"):
            assert retry[field] == human[field], (retry, human)
        assert set(retry["execute"]) == {"codex", "pi"}, retry
        assert set(retry["kept"]) == {"diff", "claude"}, retry
        check_failure_view(weave, cwd, env, old, blocked, retry)
        assert set(receipts(cwd)) == {"git-1", "claude-1", "codex-1"}
        assert timeline_view(call(client, "weave_run", {"run_id": run_id})) == timeline_view(old)

        cli(weave, cwd, env, "approve", retry["proposal"], "--yes")
        repaired = execute(client, retry["proposal"], failed=False)
        assert repaired["run_id"] == run_id and repaired["revision"] > revision, repaired
        new, steps = check_summary(client, weave, cwd, env, repaired, "succeeded")
        for kept in ("diff", "claude"):
            assert new["nodes"][kept] == old["nodes"][kept], (old, new)
        assert new["nodes"]["diff"]["output"] == DIFF, new
        assert new["nodes"]["claude"]["output"] == CLAUDE, new
        assert new["nodes"]["codex"]["output"] == CODEX, new
        assert new["nodes"]["pi"]["output"] == PI, new
        check_repaired_view(weave, cwd, env, new, steps)
        check_receipts(cwd, run_id, graph)
        check_journal(weave, cwd, env, repaired, graph)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve()
    with tempfile.TemporaryDirectory(prefix="weave-mcp-handoff-") as directory:
        cwd = Path(directory)
        env = offline_env(cwd)
        graph = edit_handoff(weave, cwd, env)
        run_and_retry(weave, cwd, env, graph)
    print("PASS phone handoff, saved review, terminal diagnosis and scoped MCP retry")


if __name__ == "__main__":
    main()
