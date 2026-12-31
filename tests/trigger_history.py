"""Follow one webhook through recovery without changing its saved sample."""

import argparse
import json
import tempfile
from contextlib import chdir
from pathlib import Path
from time import monotonic, sleep

import trigger_receipts as hooks
from inspect_inputs import Clipboard, Kitty
from mcp_stdio import StdioClient, tool_payload
from recovery_path import ESC

ORIGIN = {"kind": "webhook", "id": "inbox", "input": "event"}
KEY = "delivery-history-private"
BODY = {"ticket": 2**100 + 9, "title": "private report 🧵\nsecond line"}
SAMPLE = {"sample": "manual-private"}
EVENT = {"kind": "webhook", "trigger": "inbox", "delivery_id": KEY, "body": BODY}
# The receiving process may care about number spellings, escapes and ordering.
WIRE = json.dumps(EVENT, separators=(",", ":")).encode()

WORK = """
if [ -z "$WEAVE_RUN_ID" ]; then exec cat; fi
printf '%s\\n' "$WEAVE_ATTEMPT" >> attempts
cat > "request.$WEAVE_ATTEMPT"
if [ "$WEAVE_ATTEMPT" = 1 ]; then
    echo private-diagnostic >&2
    exit 5
fi
cat "request.$WEAVE_ATTEMPT"
"""


def fixture():
    return {
        "version": 1,
        "triggers": [ORIGIN],
        "nodes": [
            {"id": "event", "task": {"kind": "json_input", "value": SAMPLE}},
            {"id": "work", "task": {
                "kind": "shell", "command": WORK, "inputs": {"request": "json"}, "output": "json",
            }},
            {"id": "retained", "task": {
                "kind": "shell", "command": "echo kept >> keeps && cat",
                "inputs": {"data": "json"}, "output": "json",
            }},
            {"id": "received", "task": {"kind": "json_output"}},
        ],
        "edges": [
            {"from": "event.out", "to": "work.request"},
            {"from": "event.out", "to": "retained.data"},
            {"from": "work.out", "to": "received.in"},
        ],
    }


def check_history(run, attempt):
    row, = hooks.cli("runs", hooks.FILE)
    saved = hooks.cli("show", run)
    listing = json.dumps(row)
    assert KEY not in listing and "private report" not in listing
    assert row["trigger"] == saved["trigger"] == ORIGIN
    assert row["run_id"] == saved["run_id"] == run
    assert row["revision"] == saved["revision"]
    assert row["status"] == saved["status"] == ("failed" if attempt == 1 else "succeeded")
    snapshot = hooks.cli("show", run, "--workflow")
    assert snapshot["nodes"][0]["task"]["value"] == EVENT
    assert snapshot["triggers"] == [ORIGIN]
    nodes = saved["nodes"]
    assert nodes["event"]["attempt"] == nodes["retained"]["attempt"] == 1
    assert nodes["event"]["output"].encode() == nodes["retained"]["output"].encode() == WIRE
    assert nodes["work"]["attempt"] == attempt
    assert nodes["received"]["status"] == ("blocked" if attempt == 1 else "succeeded")
    entry = hooks.cli("show", run, "--inputs", "work")
    binding = entry["inputs"]["request"]
    assert entry["revision"] == row["revision"] and entry["attempt"] == attempt
    assert binding["type"] == "json" and binding["source"] == "event"
    assert binding["value"].encode() == Path(f"request.{attempt}").read_bytes() == WIRE
    assert binding["bytes"] == len(WIRE)
    return saved


def check_mcp(saved):
    def read(name, args=None):
        result = client.call_tool(name, args or {})
        raw = hooks.private(json.dumps(result).encode())
        for private in (KEY, "private report", str(BODY["ticket"]), "manual-private", "private-diagnostic"):
            assert private.encode() not in raw, f"{name} disclosed private run data"
        assert not result["isError"], result
        return tool_payload(result)

    args = ["--file", str(hooks.FILE), "--history", "--read-only"]
    with StdioClient(hooks.WEAVE, Path.cwd(), hooks.env(), args=args) as client:
        client.discover()
        row, = read("weave_runs")["runs"]
        target = {"run_id": saved["run_id"]}
        detail = read("weave_run", target)
        for key in ("run_id", "revision", "status", "trigger"):
            assert row[key] == detail[key] == saved[key], key
        steps = {step["id"]: step for step in detail["steps"]}
        for name, node in saved["nodes"].items():
            assert steps[name]["status"] == node["status"]
            assert steps[name]["attempt"] == node["attempt"]
        if saved["status"] == "failed":
            assert steps["received"]["blocked_by"] == ["work"]
            preview = read("weave_preview_recovery", {
                **target, "action": "retry", "from": "work", "revision": saved["revision"],
            })
            assert preview["trigger"] == ORIGIN
            assert set(preview["kept"]) == {"event", "retained"}
            assert preview["execute"] == ["work", "received"] and not preview.get("proposal")


def inspect(saved, screen, cols, rows, *, changed=False):
    args = [hooks.WEAVE, "edit", *([] if screen is Kitty else ["--text"]),
            *(["--mobile"] if cols < 124 else []), hooks.FILE]
    env = {**hooks.env(), "TERM": "xterm-256color", "SSH_TTY": "/dev/test"}
    with screen(args, Path.cwd(), env, cols, rows) as ui:
        ui.send(b"u")
        ui.find("inbox")
        assert KEY not in ui.text() and "private report" not in ui.text()
        ui.send(b"\r")
        if changed:
            ui.find("Workflow changed")
            ui.send(ESC)
            return
        ui.find(f"r{saved['revision']}")
        ui.send(b"i")
        ui.send(b"\t")
        ui.send(b"b")
        ui.find("Saved inputs")
        ui.find("request")
        ui.send(b"\r")
        ui.find("event.out")
        ui.send(b"c")
        assert ui.copied == WIRE
        for _ in range(3):
            ui.send(ESC)


def exercise():
    original = json.dumps(fixture(), indent=2).encode()
    hooks.FILE.write_bytes(original)
    with hooks.listener() as (_, address):
        run = hooks.post(address, KEY, 202, BODY)
        deadline = monotonic() + 6
        while hooks.cli("show", run)["status"] == "running":
            assert monotonic() < deadline, "triggered run did not finish"
            sleep(0.01)

    first = check_history(run, 1)
    check_mcp(first)
    inspect(first, Clipboard, 22, 9)
    inspect(first, Kitty, 124, 35)
    assert hooks.FILE.read_bytes() == original

    # Changing the original sample or an unrelated task must remain visible.
    for index, name, value in [(0, "value", {}), (2, "command", "printf changed")]:
        edited = json.loads(original)
        edited["nodes"][index]["task"][name] = value
        hooks.FILE.write_text(json.dumps(edited))
        inspect(first, Clipboard, 38, 20, changed=True)
    moved = json.loads(original)
    moved["nodes"][0]["position"] = {"x": 17, "y": 29}
    positioned = json.dumps(moved).encode()
    hooks.FILE.write_bytes(positioned)
    inspect(first, Kitty, 38, 20)
    assert hooks.FILE.read_bytes() == positioned
    hooks.FILE.write_bytes(original)

    retry = ("retry", run, "--from", "work", "--revision", str(first["revision"]))
    preview = hooks.cli(*retry, "--dry-run")
    assert preview["trigger"] == ORIGIN
    assert set(preview["kept"]) == {"event", "retained"}
    assert preview["execute"] == ["work", "received"]
    assert Path("attempts").read_text() == "1\n"
    result = hooks.cli(*retry)
    final = check_history(run, 2)
    assert result == final and final["revision"] > first["revision"]
    for name in ("event", "retained"):
        assert final["nodes"][name] == first["nodes"][name]
    assert final["nodes"]["received"]["output"].encode() == WIRE
    check_mcp(final)
    inspect(final, Kitty, 22, 9)
    inspect(final, Clipboard, 124, 35)
    records = hooks.cli("show", run, "--history")
    assert max(record["revision"] for record in records) == final["revision"]
    changed = {record["step"] for record in records if record["revision"] > first["revision"]}
    assert changed == {"work", "received"}
    assert Path("attempts").read_text() == "1\n2\n" and Path("keeps").read_text() == "kept\n"
    manual = hooks.cli("run", hooks.FILE, "--ephemeral")
    assert json.loads(manual["nodes"]["received"]["output"]) == SAMPLE
    assert "trigger" not in manual and hooks.FILE.read_bytes() == original
    assert hooks.cli("show", run) == final


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    hooks.WEAVE = parser.parse_args().weave.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="weave-trigger-history-") as directory, chdir(directory):
        exercise()
    print("PASS triggered history, retained inputs, unchanged sample and redacted MCP retry")
