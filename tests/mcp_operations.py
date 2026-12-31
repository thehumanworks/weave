"""Check run proposal authority, archived retry and scoped MCP disclosure."""

import argparse
import json
import shlex
import subprocess
import tempfile
from pathlib import Path

from mcp_edit import EXAMPLES, PHONE, listed_tools
from mcp_stdio import StdioClient, isolated_env, tool_payload

OTHER = "other.json"
MISSING = "0000000000000000"
COMMAND = "private-command-sentinel"
STDERR = "private-stderr-sentinel"
OUTPUT = "private-output-sentinel"
INPUT = "private-input-sentinel"
OUTSIDE = "private-outside-path.txt"
TRACE = "attempts"
GRANTED = ("--jobs", "2", "--timeout", "5")
RUN = "weave_preview_run"
RECOVERY = "weave_preview_recovery"
EXECUTE = "weave_execute"
RUNS = "weave_runs"
DETAILS = "weave_run"
OPERATIONS = {RUN, RECOVERY, EXECUTE, RUNS, DETAILS}


def prepare(cwd, state, *, file=PHONE, history=False, run=False, edit=False, limits=()):
    args = [] if file is None else ["--file", file]
    if history:
        args.append("--history")
    if run:
        args.append("--allow-run")
    if edit:
        args.append("--allow-edit")
    if not (run or edit):
        args.append("--read-only")
    return args + list(limits), {**isolated_env(cwd), "WEAVE_STATE_DIR": str(state)}


def client_for(weave, cwd, state, **options):
    args, env = prepare(cwd, state, **options)
    return StdioClient(weave, cwd, env, timeout=15, args=args)


def cli(weave, cwd, state, *arguments, code=0, structured=False):
    _, env = prepare(cwd, state)
    result = subprocess.run(
        [weave, *arguments], cwd=cwd, env=env, capture_output=True, timeout=15,
    )
    assert result.returncode == code, result
    return json.loads(result.stdout) if structured else result.stdout.decode("utf-8")


def tool(client, name, args=None, *, failed=False, code=None):
    result = client.call_tool(name, args or {})
    assert result.get("isError", False) is failed, result
    payload = tool_payload(result)
    root = Path(client.env["WEAVE_STATE_DIR"]).parent
    wire = json.dumps(result, ensure_ascii=False)
    for private in (COMMAND, STDERR, OUTPUT, INPUT, OUTSIDE, str(root), str(root.resolve())):
        assert private not in wire, (name, private, result)
    if code is not None:
        assert payload["code"] == code and payload["message"] and payload["hint"], payload
    return payload


def workflow():
    command = (
        f"printf '%s\\n' '{STDERR}' >&2; "
        f"printf '%s\\n' \"$WEAVE_ATTEMPT\" >> \"{TRACE}.$WEAVE_RUN_ID\"; "
        f"test -f continue-retry && printf '%s\\n' '{OUTPUT}'; # {COMMAND}"
    )
    return {
        "version": 1,
        "nodes": [
            {"id": "seed", "task": {"kind": "text_input", "value": INPUT}},
            {"id": "bad", "task": {"kind": "shell", "command": command, "inputs": {"in": "text"}}},
        ],
        "edges": [{"from": "seed.out", "to": "bad.in"}],
    }


def requested_recovery(view):
    return {"run_id": view["run_id"], "revision": view["revision"], "action": "retry", "from": "bad"}


def snapshot(client):
    view = tool(client, "weave_workflow")
    assert view["valid"] is True and view["base"], view
    return view["base"]


def run_preview(client):
    return tool(client, RUN, {"base": snapshot(client)})


def execute(client, identifier, *, failed=False, code=None):
    return tool(client, EXECUTE, {"proposal": identifier}, failed=failed, code=code)


def deny_execute(client, identifier, code=None):
    result = execute(client, identifier, failed=True, code=code)
    assert "run_id" not in result and result.get("code") and result.get("hint"), result


def check_discovery(weave, cwd, state):
    examples = (
        ({"history": True}, {RUN, RECOVERY, RUNS, DETAILS}),
        ({"file": None}, set()),
        ({}, {RUN}),
        ({"run": True}, {RUN, EXECUTE}),
        ({"run": True, "history": True}, OPERATIONS),
    )
    for options, expected in examples:
        with client_for(weave, cwd, state, **options) as client:
            client.discover()
            actual = listed_tools(client) & OPERATIONS
            assert actual == expected, (options, actual, expected)
            if options == {"history": True} or options == {}:
                assert not run_preview(client).get("proposal")
                client.expect_error("tools/call", {"name": EXECUTE, "arguments": {}}, -32602)

    _, env = prepare(cwd, state)
    with StdioClient(weave, cwd, env, args=["--history"]) as client:
        client.discover()
        assert listed_tools(client) & OPERATIONS == OPERATIONS
        for item in client.request("tools/list")["tools"]:
            if item["name"] in (RUNS, DETAILS, RECOVERY):
                assert "file" in item["inputSchema"]["properties"]
    for flag in ("--allow-run", "--allow-edit"):
        result = subprocess.run(
            [weave, "mcp", "--read-only", flag], cwd=cwd, env=env, input=b"",
            capture_output=True, timeout=5,
        )
        assert result.returncode == 2 and not result.stdout, result


def check_hidden_history(weave, cwd, elsewhere, state):
    unrelated = []
    for directory, filename in ((cwd, OTHER), (elsewhere, PHONE)):
        run = cli(weave, directory, state, "run", filename, "--json", code=1, structured=True)
        assert run["status"] == "failed", run
        unrelated.append(run)
        # These runs have finished. Removing their disposable lock files lets
        # us detect a later unauthorized acquisition of a per-run lock.
        (state / (run["run_id"] + ".lock")).unlink()

    lock_ids = [MISSING, *(run["run_id"] for run in unrelated)]
    with client_for(weave, cwd, state, history=True) as client:
        client.discover()
        assert tool(client, RUNS)["runs"] == []
        missing = tool(client, DETAILS, {"run_id": MISSING}, failed=True)
        for run in unrelated:
            hidden = tool(client, DETAILS, {"run_id": run["run_id"]}, failed=True)
            assert hidden == missing, (hidden, missing)
            tool(client, RECOVERY, requested_recovery(run), failed=True)
        tool(client, RECOVERY, requested_recovery({"run_id": MISSING, "revision": 2}), failed=True)
    assert all(not (state / (run_id + ".lock")).exists() for run_id in lock_ids)
    with client_for(weave, cwd, state, file=None, history=True) as client:
        client.discover()
        assert tool(client, RUNS, {"file": PHONE})["runs"] == []
        sibling = unrelated[0]
        run_id = sibling["run_id"]
        [row] = tool(client, RUNS, {"file": OTHER})["runs"]
        assert row["run_id"] == run_id
        for run in unrelated:
            hidden = tool(client, DETAILS, {"file": PHONE, "run_id": run["run_id"]}, failed=True)
            assert hidden == missing
            tool(client, RECOVERY, {"file": PHONE, **requested_recovery(run)}, failed=True)
        assert tool(client, DETAILS, {"file": OTHER, "run_id": run_id})["status"] == "failed"
        preview = tool(client, RECOVERY, {"file": OTHER, **requested_recovery(sibling)})
        assert "proposal" not in preview and preview["kept"] == ["seed"]
        tool(client, RUNS, {"file": "../elsewhere/" + PHONE}, failed=True, code="file_scope")
    return unrelated


def check_file_tasks(weave, cwd, state):
    outside = cwd.parent / OUTSIDE
    outside.write_text(INPUT, encoding="utf-8")
    absent = outside.with_suffix(".out")
    selected = cwd / "native.json"
    for kind, path in (("file_input", outside), ("file_output", absent)):
        graph = {
            "version": 1,
            "nodes": [{"id": "io", "task": {"kind": kind, "path": "../" + path.name}}],
            "edges": [],
        }
        if kind == "file_output":
            graph["nodes"].append({"id": "seed", "task": {"kind": "text_input", "value": INPUT}})
            graph["edges"].append({"from": "seed.out", "to": "io.in"})
        selected.write_text(json.dumps(graph), encoding="utf-8")
        with client_for(weave, cwd, state, file=selected.name, run=True, history=True) as client:
            client.discover()
            denied = tool(client, RUN, {"base": snapshot(client)}, failed=True, code="file_scope")
            assert "proposal" not in denied, denied
    assert outside.read_text(encoding="utf-8") == INPUT and not absent.exists()


def denied_grants(weave, cwd, elsewhere, state, base, identifier):
    peers = (
        (cwd, OTHER, GRANTED),
        (elsewhere, PHONE, GRANTED),
        (cwd, PHONE, ("--jobs", "1", "--timeout", "5")),
        (cwd, PHONE, ("--jobs", "2", "--timeout", "6")),
    )
    for location, filename, limits in peers:
        with client_for(
            weave, location, state, file=filename, run=True, history=True, limits=limits,
        ) as peer:
            peer.discover()
            assert snapshot(peer) == base, "All scopes must use byte-identical document fixtures"
            deny_execute(peer, identifier)


def check_run_and_retry(weave, cwd, elsewhere, state, graph, unrelated):
    selected = cwd / PHONE
    source_bytes = selected.read_bytes()
    with client_for(
        weave, cwd, state, history=True, run=True, edit=True, limits=GRANTED,
    ) as client:
        client.discover()
        original = run_preview(client)["proposal"]
        cli(weave, cwd, state, "approve", original, "--yes")
        formatted = (json.dumps(graph, indent=2) + "\n").encode("utf-8")
        assert formatted != source_bytes
        selected.write_bytes(formatted)
        deny_execute(client, original, "stale_base")
        assert not tool(client, RUNS)["runs"]
        assert {path.name for path in cwd.glob(TRACE + ".*")} == {
            TRACE + "." + unrelated[0]["run_id"]
        }

        base = snapshot(client)
        (cwd / OTHER).write_bytes(formatted)
        (elsewhere / PHONE).write_bytes(formatted)
        identifier = run_preview(client)["proposal"]
        assert identifier != original
        cli(weave, elsewhere, state, "approve", identifier, "--yes", code=2)
        cli(weave, cwd, state, "approve", identifier, "--yes")
        cli(weave, cwd, state, "approve", identifier, "--yes", code=2)
        tool(client, "weave_apply", {"proposal": identifier}, failed=True)
        edit = tool(client, "weave_propose", {
            "base": base,
            "add_nodes": [{"id": "extra", "task": {"kind": "text_input", "value": "extra"}}],
            "connect": [],
        })["proposal"]
        cli(weave, cwd, state, "approve", edit, "--yes")
        deny_execute(client, edit)
        denied_grants(weave, cwd, elsewhere, state, base, identifier)
        assert selected.read_bytes() == formatted
        assert not tool(client, RUNS)["runs"]

        failed = execute(client, identifier, failed=True)
        run_id = failed["run_id"]
        assert failed["status"] == "failed", failed
        traces = cwd / (TRACE + "." + run_id)
        assert traces.read_text() == "1\n"
        run_snapshot = (run_id, failed["revision"], failed["status"])
        assert [
            (row["run_id"], row["revision"], row["status"]) for row in tool(client, RUNS)["runs"]
        ] == [run_snapshot]
        deny_execute(client, identifier)
        cli(weave, cwd, state, "approve", identifier, "--yes", code=2)
        assert traces.read_text() == "1\n"

        recovery = requested_recovery(failed)
        with client_for(weave, cwd, state, history=True) as read_only:
            read_only.discover()
            view = tool(read_only, RECOVERY, recovery)
            assert view["execute"] == ["bad"] and view["kept"] == ["seed"], view
            assert not view.get("proposal"), view
            assert tool(read_only, DETAILS, {"run_id": run_id})["status"] == "failed"
        stale = tool(client, RECOVERY, recovery)["proposal"]
        cli(weave, cwd, state, "approve", stale, "--yes")
        advanced = cli(
            weave, cwd, state, "retry", run_id, "--from", "bad", "--revision",
            str(failed["revision"]), "--json", code=1, structured=True,
        )
        assert advanced["revision"] > failed["revision"] and traces.read_text() == "1\n2\n"
        deny_execute(client, stale, "stale_revision")
        tool(client, RECOVERY, recovery, failed=True, code="stale_revision")
        assert traces.read_text() == "1\n2\n"

        # Recovery reads the saved workflow even though this valid on-disk
        # graph could execute a different command at the same node ID.
        replacement = json.loads(source_bytes)
        replacement["nodes"][1]["task"]["command"] = "printf wrong > wrong-workflow-ran"
        selected.write_text(json.dumps(replacement), encoding="utf-8")
        (cwd / "continue-retry").touch()
        with client_for(weave, cwd, state, file=None, history=True, run=True, limits=GRANTED) as workspace:
            workspace.discover()
            retry = tool(workspace, RECOVERY, {"file": PHONE, **requested_recovery(advanced)})
            assert retry["file"] == PHONE
        assert retry["execute"] == ["bad"] and retry["kept"] == ["seed"], retry
        assert traces.read_text() == "1\n2\n"
        cli(weave, cwd, state, "approve", retry["proposal"], "--yes")
        with client_for(weave, cwd, state, run=True, limits=GRANTED) as no_history:
            no_history.discover()
            deny_execute(no_history, retry["proposal"])
        final = execute(client, retry["proposal"])
        assert final["run_id"] == run_id and final["revision"] > advanced["revision"], final
        assert final["status"] == "succeeded" and traces.read_text() == "1\n2\n3\n", final
        assert not (cwd / "wrong-workflow-ran").exists()

        local = cli(weave, cwd, state, "show", run_id, "--json", structured=True)
        assert local["nodes"]["bad"]["output"] == OUTPUT + "\n", local
        assert local["nodes"]["bad"]["stderr"] == STDERR + "\n", local
        assert local["nodes"]["seed"]["output"] == INPUT, local


def check_rollback(weave, cwd, state, automatic):
    # Undo after a failed start is still a failed start. An explicitly
    # requested undo succeeds when the same hook completes.
    file = "automatic.json" if automatic else "explicit.json"
    graph = json.loads((EXAMPLES / "recovery.json").read_bytes())
    graph["on_failure"] = "rollback" if automatic else "keep"
    graph["nodes"][0]["task"]["command"] = f"printf '%s' {INPUT}"
    graph["nodes"][0]["task"]["compensate"] = f"cat > {file}.receipt"
    (cwd / file).write_text(json.dumps(graph))
    with client_for(weave, cwd, state, file=file, run=True, history=True) as client:
        client.initialize()
        start = run_preview(client)["proposal"]
        cli(weave, cwd, state, "approve", start, "--yes")
        view = execute(client, start, failed=True, code="run_incomplete")
        if not automatic:
            assert view["status"] == "failed" and view["can_rollback"], view
            preview = tool(client, RECOVERY, {
                "run_id": view["run_id"], "revision": view["revision"], "action": "rollback",
            })
            assert preview["execute"] == ["reserve"] and not (cwd / f"{file}.receipt").exists()
            cli(weave, cwd, state, "approve", preview["proposal"], "--yes")
            view = execute(client, preview["proposal"])
        saved = cli(weave, cwd, state, "show", view["run_id"], "--json", structured=True)
        assert view["status"] == saved["status"] == "rolled_back", view
        assert not saved["success"] and saved["nodes"]["review"]["status"] == "failed"
        assert view["steps"][0]["rollback"]["status"] == "succeeded"
        assert (cwd / f"{file}.receipt").read_text() == INPUT


def check_loop(weave, cwd):
    state = cwd / "new-state"
    file = "loop.json"
    (cwd / file).write_bytes((EXAMPLES / file).read_bytes())
    with client_for(weave, cwd, state, file=file, history=True) as client:
        client.discover()
        assert tool(client, RUNS)["runs"] == [] and not state.exists()
        results = [
            cli(weave, cwd, state, "run", file, "--json", structured=True) for _ in range(2)
        ]
        listing = tool(client, RUNS, {"limit": 1})
        assert listing["runs"][0]["run_id"] == results[-1]["run_id"]
        previous = tool(client, RUNS, {"limit": 1, "offset": listing["next_offset"]})
        assert previous["runs"][0]["run_id"] == results[0]["run_id"]
        assert "next_offset" not in previous
        params = {"run_id": results[0]["run_id"], "limit": 5}
        steps = []
        while True:
            view = tool(client, DETAILS, params)
            assert view["revision"] == results[0]["revision"]
            assert "sed -n" not in json.dumps(view) and "/approved" not in json.dumps(view)
            steps.extend(view["steps"])
            if "next_offset" not in view:
                break
            params["offset"] = view["next_offset"]
            assert params["offset"] == len(steps)
        assert len(steps) == view["step_count"] == len(results[0]["nodes"])
        decisions = [s for s in steps if s["kind"] == "decision"]
        assert [s.get("selected") for s in decisions] == [["false"], ["false"], ["true"], None]
        assert decisions[-1]["status"] == "skipped"
        publish = next(s for s in steps if s["id"] == "publish")
        assert publish["input_status"]["in"] == {"source": "decide/@3", "status": "available"}


def check_recursive(weave, cwd, state):
    # A normal Weave task inherits a run ID. A nested server in that task
    # must refuse its own execution grant before handling any messages.
    file = "nested.json"
    task = {"kind": "shell", "command": shlex.join([
        str(weave), "mcp", "--file", file, "--allow-run",
    ])}
    graph = {"version": 1, "nodes": [{"id": "nested", "task": task}], "edges": []}
    (cwd / file).write_text(json.dumps(graph))
    result = cli(weave, cwd, state, "run", file, "--json", structured=True, code=1)
    assert "recursive MCP" in result["nodes"]["nested"]["stderr"], result


def nested(nodes, edges, output, depth, width):
    name = "inner"
    wrapper = "w" * width
    definitions = {name: {"nodes": nodes, "edges": edges, "output": output, "inputs": {}}}
    for i in range(depth - 1):
        parent = f"wrapper{i}"
        definitions[parent] = {
            "nodes": [{"id": wrapper, "task": {"use": name}}],
            "edges": [], "output": wrapper + ".out", "inputs": {},
        }
        name = parent
    return {"version": 1, "nodes": [{"id": wrapper, "task": {"use": name}}],
            "edges": [], "definitions": definitions}


def check_selective_path(weave, cwd, state):
    # All valid step IDs, including the longest package prefixes, must be
    # selectable without authorizing a retry of unrelated failures.
    file = "deep.json"
    names = ["left", "right"]
    nodes = [{"id": n, "task": {"kind": "shell", "command": "exit 1"}} for n in names]
    nodes.append({"id": "both", "task": {"kind": "join", "inputs": {n: "text" for n in names}}})
    edges = [{"from": n + ".out", "to": "both." + n} for n in names]
    (cwd / file).write_text(json.dumps(nested(nodes, edges, "both.out", 16, 64)))
    start = cli(weave, cwd, state, "run", file, "--json", structured=True, code=1)
    with client_for(weave, cwd, state, file=file, history=True) as client:
        client.discover()
        view = tool(client, DETAILS, {"run_id": start["run_id"]})
        failed = [s["id"] for s in view["steps"] if s["status"] == "failed"]
        assert len(failed) == 2 and len(failed[0]) > 1024
        args = dict(requested_recovery(view), **{"from": failed[0]})
        preview = tool(client, RECOVERY, args)
        assert preview["execute"] == failed[:1] and preview["retained_failures"] == failed[1:]


def check_large_result(weave, cwd, state):
    # Expanded bindings and their resolved sources can grow well past the
    # wire limit even for a compact, ordinary v1 file.
    nodes = [{"id": "step0", "task": {"kind": "text_input", "value": INPUT}}]
    edges = []
    for i in range(1, 21):
        ports = {f"p{j}": "text" for j in range(26)}
        nodes.append({"id": f"step{i}", "task": {
            "kind": "shell", "command": "cat >/dev/null; printf 1 >> counter; printf end",
            "inputs": ports,
        }})
        edges.extend({"from": f"step{i-1}.out", "to": f"step{i}.{p}"} for p in ports)
    graph = nested(nodes, edges, "step20.out", 10, 50)
    file = "large.json"
    (cwd / file).write_text(json.dumps(graph))
    with client_for(weave, cwd, state, file=file, run=True) as client:
        client.discover()
        proposal = run_preview(client)["proposal"]
        cli(weave, cwd, state, "approve", proposal, "--yes")
        result = client.call_tool(EXECUTE, {"proposal": proposal})
        assert (cwd / "counter").read_text() == "1" * 20
        view = tool_payload(result)
        assert not result["isError"] and view["status"] == "succeeded", view.get("code")
        assert view["run_id"] and view["revision"] and view["next_offset"] == len(view["steps"])
        deny_execute(client, proposal)
    with client_for(weave, cwd, state, file=file, history=True) as client:
        client.discover()
        offset = 0
        while offset < len(nodes):
            page = tool(client, DETAILS, {"run_id": view["run_id"], "offset": offset})
            assert page["revision"] == view["revision"] and page["steps"]
            for step in page["steps"]:
                assert step["id"].endswith(f"/step{offset}") and step["status"] == "succeeded"
                offset += 1
            assert page.get("next_offset", len(nodes)) == offset
        assert (cwd / "counter").read_text() == "1" * 20


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve()
    with tempfile.TemporaryDirectory(prefix="weave-mcp-operations-") as directory:
        root = Path(directory)
        cwd, elsewhere, state = root / "current", root / "elsewhere", root / "state"
        cwd.mkdir()
        elsewhere.mkdir()
        graph = workflow()
        for path in (cwd / PHONE, cwd / OTHER, elsewhere / PHONE):
            path.write_text(json.dumps(graph), encoding="utf-8")
        check_discovery(weave, cwd, state)
        unrelated = check_hidden_history(weave, cwd, elsewhere, state)
        check_file_tasks(weave, cwd, state)
        check_run_and_retry(weave, cwd, elsewhere, state, graph, unrelated)
        check_loop(weave, cwd)
        check_recursive(weave, cwd, state)
        check_large_result(weave, cwd, state)
        check_selective_path(weave, cwd, state)
        for automatic in (False, True):
            check_rollback(weave, cwd, state, automatic)
    print("PASS MCP operation grants, private scoped history and archived recovery")


if __name__ == "__main__":
    main()
