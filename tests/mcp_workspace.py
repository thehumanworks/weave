"""Use an unconfigured MCP subprocess to create, extend and run a workflow."""

import argparse
import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path
from time import monotonic, sleep

from mcp_edit import apply, call, check_result, cli, layout_oracle, listed_tools
from mcp_stdio import StdioClient, isolated_env, modern_params

FILE = "demo.json"
TEXT = "Hello, café 🧵\n"
GRAPH = {
    "version": 1,
    "definitions": {
        "record": {
            "kind": "shell",
            "command": "printf '%s\\n' \"$WEAVE_RUN_ID\" >> launches; cat",
            "inputs": {"in": "text"},
        },
    },
    "nodes": [
        {"id": "message", "task": {"kind": "text_input", "value": TEXT}},
        {"id": "echo", "task": {"use": "record"}},
    ],
    "edges": [{"from": "message.out", "to": "echo.in"}],
}
DOCUMENT = json.dumps(GRAPH, ensure_ascii=False)


def check_workspace(weave, cwd):
    selected = cwd / FILE
    launches = cwd / "launches"
    assert not list(cwd.iterdir())
    with StdioClient(weave, cwd) as client:
        client.discover()
        tools = {item["name"]: item for item in client.request("tools/list")["tools"]}
        assert {"weave_create", "weave_propose", "weave_apply", "weave_workflow",
                "weave_preview_run", "weave_execute"} <= tools.keys(), tools.keys()
        assert not {"weave_runs", "weave_run", "weave_preview_recovery"} & tools.keys()
        for name in ("weave_create", "weave_workflow", "weave_propose", "weave_preview_run"):
            schema = tools[name]["inputSchema"]
            assert "file" in schema["properties"] and "file" not in schema.get("required", [])
        for name in ("weave_create", "weave_propose", "weave_apply", "weave_preview_run",
                     "weave_execute"):
            assert tools[name]["annotations"]["readOnlyHint"] is False, name

        create = call(client, "weave_create", {"file": FILE, "document": DOCUMENT})
        assert create["valid"] and create["preflight"] == "not_checked" and create["file"] == FILE
        assert create["diff"]["added_nodes"] == ["message", "echo"]
        assert create["diff"]["added_edges"] == GRAPH["edges"]
        assert create["diff"]["placed"] == ["message", "echo"]
        assert "launches" not in json.dumps(create)
        identifier = create["proposal"]
        review = cli(weave, cwd, "approve", identifier)
        assert all(item in review for item in (FILE, "record", "launches", "message")), review
        apply(client, identifier, error=True, code="approval_required")
        assert not selected.exists() and not launches.exists()
        cli(weave, cwd, "approve", identifier, "--yes")
        assert not selected.exists()
        with StdioClient(weave, cwd, args=["--file", "other.json"]) as pinned:
            pinned.discover()
            apply(pinned, identifier, error=True)
            call(pinned, "weave_create", {"file": FILE, "document": DOCUMENT}, error=True)
            assert not selected.exists() and not (cwd / "other.json").exists()
        created = apply(client, identifier)
        assert created["file"] == FILE and created["applied"] is True
        assert created["diff"] == create["diff"]
        apply(client, identifier, error=True)
        call(client, "weave_create", {"file": FILE, "document": DOCUMENT}, error=True)
        before = selected.read_bytes()
        assert before == layout_oracle(weave, cwd, GRAPH)
        # Omission always means workflow.json, even after a call with an explicit name.
        call(client, "weave_workflow", error=True, code="file_unavailable")
        view = call(client, "weave_workflow", {"file": FILE})
        assert view["file"] == FILE
        base = view["base"]
        assert base == created["base"] == create["result"] == hashlib.sha256(before).hexdigest()

        output = {"id": "result", "task": {"kind": "text_output"}}
        edge = {"from": "echo.out", "to": "result.in"}
        edit = call(client, "weave_propose", {
            "file": FILE, "base": base, "add_nodes": [output], "connect": [edge],
        })
        assert edit["file"] == FILE
        apply(client, edit["proposal"], error=True, code="approval_required")
        cli(weave, cwd, "approve", edit["proposal"], "--yes")
        assert selected.read_bytes() == before
        updated = apply(client, edit["proposal"])
        assert updated["file"] == FILE
        after = selected.read_bytes()
        assert updated["base"] == hashlib.sha256(after).hexdigest() != base
        saved = json.loads(after)
        assert saved["nodes"][:-1] == json.loads(before)["nodes"]
        assert saved["nodes"][-1]["id"] == "result" and saved["edges"][-1] == edge
        assert not (cwd / "workflow.json").exists()

        run = call(client, "weave_preview_run", {"file": FILE, "base": updated["base"]})
        assert run["file"] == FILE
        claim = {"proposal": run["proposal"]}
        call(client, "weave_execute", claim, error=True, code="approval_required")
        cli(weave, cwd, "approve", run["proposal"], "--yes")
        assert not launches.exists() and json.loads(cli(weave, cwd, "runs", "--json")) == []
        result = call(client, "weave_execute", claim)
        assert result["file"] == FILE and result["status"] == "succeeded", result
        call(client, "weave_execute", claim, error=True)
        assert launches.read_text().splitlines() == [result["run_id"]]
        local = json.loads(cli(weave, cwd, "show", result["run_id"], "--json"))
        assert local["nodes"]["result"]["output"] == TEXT, local
        assert selected.read_bytes() == after
    print("PASS default MCP creates, extends and runs a workflow with one grant per action")


def check_creation_races(weave, cwd):
    with StdioClient(weave, cwd) as client:
        client.initialize()
        duplicate = DOCUMENT.replace('"version": 1', '"version": 2, "version": 1')
        invalid = client.call_tool("weave_create", {"document": duplicate})
        assert invalid.get("isError") and "proposal" not in invalid["structuredContent"], invalid
        assert invalid["structuredContent"]["diagnostics"][0]["code"] == "duplicate_key"
        target = cwd / "workflow.json"
        create = call(client, "weave_create", {"document": DOCUMENT})
        assert create["file"] == target.name
        cli(weave, cwd, "approve", create["proposal"], "--yes")
        target.write_bytes(b"concurrent human edit")
        apply(client, create["proposal"], error=True)
        assert target.read_bytes() == b"concurrent human edit"
        target.unlink()
        fresh = call(client, "weave_create", {"document": DOCUMENT})
        cli(weave, cwd, "approve", fresh["proposal"], "--yes")
        saved = apply(client, fresh["proposal"])
        assert call(client, "weave_workflow")["base"] == saved["base"]
        target.unlink()
        # Even after the name becomes vacant again, replay must not recreate it.
        apply(client, fresh["proposal"], error=True)
        assert not target.exists()
    # Two independent grants for the same vacant name can never both publish.
    with StdioClient(weave, cwd) as first, StdioClient(weave, cwd, args=["--file", FILE]) as second:
        pending = []
        for client, options, value in ((first, {"file": FILE}, "left"), (second, {}, "right")):
            client.discover()
            doc = DOCUMENT.replace("Hello", value)
            preview = call(client, "weave_create", {**options, "document": doc})
            cli(weave, cwd, "approve", preview["proposal"], "--yes")
            pending.append((client, {"proposal": preview["proposal"]}, value))
        requests = []
        for client, claim, value in pending:
            params = {"name": "weave_apply", "arguments": claim}
            requests.append((client, client.send_request("tools/call", params), value))
        winners = []
        for client, request_id, value in requests:
            response = client.receive()
            assert response["id"] == request_id, response
            result = response["result"]
            if result.get("isError"):
                check_result(result, error=True)
            else:
                assert check_result(result)["applied"] is True
                winners.append(value)
        assert len(winners) == 1, winners
        saved = json.loads((cwd / FILE).read_bytes())
        assert saved["nodes"][0]["task"]["value"] == TEXT.replace("Hello", winners[0])
    print("PASS default workflow name, duplicate keys, competing creates and replay after removal")


def check_lost_reply(weave, cwd):
    with StdioClient(weave, cwd) as client:
        client.discover()
        preview = call(client, "weave_create", {"file": FILE, "document": DOCUMENT})
    ticket = preview["proposal"]
    cli(weave, cwd, "approve", ticket, "--yes")
    # Drop the response without decoding any bytes. Simulate process death
    # after publication, then reopen with a new client and the same state.
    frame = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": modern_params({
        "name": "weave_apply", "arguments": {"proposal": ticket},
    })}
    path = cwd / FILE
    with subprocess.Popen(
        [weave, "mcp"], cwd=cwd, env=isolated_env(cwd), stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    ) as server:
        try:
            server.stdin.write((json.dumps(frame) + "\n").encode())
            server.stdin.flush()
            deadline = monotonic() + 5
            while not path.exists():
                assert server.poll() is None and monotonic() < deadline, "creation never published"
                sleep(0.005)
        finally:
            server.kill()
            server.wait(timeout=5)
    assert hashlib.sha256(path.read_bytes()).hexdigest() == preview["result"]
    path.unlink()
    with StdioClient(weave, cwd) as client:
        client.discover()
        apply(client, ticket, error=True, code="proposal_unavailable")
        assert not path.exists()
    print("PASS lost creation reply and process death cannot restore a spent grant")


def check_scope(weave, cwd):
    outside = cwd.parent / "outside.json"
    outside.write_text(DOCUMENT, encoding="utf-8")
    hard_target = cwd.parent / "other.json"
    hard_target.write_bytes(outside.read_bytes())
    os.link(hard_target, cwd / "hard.json")
    (cwd / "link.json").symlink_to(outside)
    (cwd / "dangling.json").symlink_to(cwd.parent / "absent.json")
    (cwd / "nested").mkdir()
    with StdioClient(weave, cwd) as client:
        client.discover()
        for name in ("../outside.json", str(outside), "hard.json", "link.json"):
            call(client, "weave_workflow", {"file": name}, error=True)
        for name in (None, 99, "", "../missing.json", str(cwd / "absolute.json"), "nested/child.json",
                     "not-json.txt", "link.json", "dangling.json", "hard.json", ".hidden.json", "-flag.json",
                     "nested\\child.json", "new\nline.json", "a" * 251 + ".json", "é" * 126 + ".json"):
            call(client, "weave_create", {"file": name, "document": DOCUMENT}, error=True)
        longest = "a" * 250 + ".json"
        assert call(client, "weave_create", {"file": longest, "document": DOCUMENT})["proposal"]
        collision = call(client, "weave_create", {"file": FILE, "document": DOCUMENT})
        cli(weave, cwd, "approve", collision["proposal"], "--yes")
        (cwd / FILE).symlink_to(outside)
        apply(client, collision["proposal"], error=True)
        assert (cwd / FILE).is_symlink()
        assert outside.read_text(encoding="utf-8") == DOCUMENT
        # Explicit pins may name workflows without a JSON extension. That
        # approval cannot widen a different server's workspace selection.
        with StdioClient(weave, cwd, args=["--file", "sketch"]) as pinned:
            pinned.discover()
            create = call(pinned, "weave_create", {"document": DOCUMENT})
            cli(weave, cwd, "approve", create["proposal"], "--yes")
            apply(client, create["proposal"], error=True, code="proposal_unavailable")
            assert not (cwd / "sketch").exists()
            apply(pinned, create["proposal"])
            assert (cwd / "sketch").is_file()
    with StdioClient(weave, cwd, args=["--read-only"]) as client:
        client.discover()
        assert listed_tools(client) == {"weave_schema", "weave_validate", "weave_inspect"}
        client.expect_error("tools/call", {
            "name": "weave_create", "arguments": {"document": DOCUMENT},
        }, -32602)
    print("PASS workspace names exclude paths and links, text-only mode refuses creation")


def check_blank_draft(weave, cwd):
    # An empty board can already contain unused private definitions. Adding
    # its first card must not disclose them as part of a new-file diff.
    selected = cwd / FILE
    selected.write_text(json.dumps({**GRAPH, "nodes": [], "edges": []}))
    with StdioClient(weave, cwd) as client:
        client.discover()
        view = call(client, "weave_workflow", {"file": FILE})
        assert view["draft"] and not view["valid"]
        proposal = call(client, "weave_propose", {
            "file": FILE, "base": view["base"], "add_nodes": [GRAPH["nodes"][0]],
        })
        assert "definitions" not in proposal["diff"], proposal
        cli(weave, cwd, "approve", proposal["proposal"], "--yes")
        result = apply(client, proposal["proposal"])
        assert result["diff"] == proposal["diff"]
        assert json.loads(selected.read_bytes())["definitions"] == GRAPH["definitions"]
    print("PASS first edit to a blank board keeps existing definitions private")


def check_modes(weave, cwd):
    selected = cwd / FILE
    selected.write_text(DOCUMENT, encoding="utf-8")
    args = {"file": FILE, "base": hashlib.sha256(selected.read_bytes()).hexdigest()}
    edit_tools = {"weave_create", "weave_propose", "weave_apply"}
    with StdioClient(weave, cwd, args=["--allow-run"]) as client:
        client.discover()
        assert not listed_tools(client) & edit_tools
        client.expect_error("tools/call", {"name": "weave_apply", "arguments": {}}, -32602)
        run = call(client, "weave_preview_run", args)
        cli(weave, cwd, "approve", run["proposal"], "--yes")

    inherited = dict(isolated_env(cwd), WEAVE_RUN_ID="1234567890abcdef")
    for options, env in ((["--allow-edit"], None), ([], inherited)):
        with StdioClient(weave, cwd, env=env, args=options) as client:
            client.discover()
            assert edit_tools <= listed_tools(client) and "weave_execute" not in listed_tools(client)
            assert "proposal" not in call(client, "weave_preview_run", args)
            client.expect_error("tools/call", {
                "name": "weave_execute", "arguments": {"proposal": run["proposal"]},
            }, -32602)
    denied = subprocess.run(
        [weave, "mcp", "--allow-run"], env=inherited, cwd=cwd,
        input=b"", capture_output=True, timeout=5,
    )
    assert denied.returncode != 0 and not denied.stdout, denied
    assert not (cwd / "launches").exists()
    print("PASS explicit MCP allowlists and recursive run guard without --file")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", required=True, type=Path)
    binary = parser.parse_args().weave.resolve()
    for check in (check_workspace, check_creation_races, check_lost_reply,
                  check_scope, check_modes, check_blank_draft):
        with tempfile.TemporaryDirectory(prefix="weave-mcp-workspace-") as folder:
            workspace = Path(folder) / "work"
            workspace.mkdir()
            check(binary, workspace)
