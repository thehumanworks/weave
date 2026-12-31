"""Exercise file-scoped, locally approved edits over MCP stdio."""

import argparse
import fcntl
import json
import os
import shutil
import stat
import subprocess
import tempfile
from pathlib import Path

from mcp_stdio import ROOT, StdioClient, isolated_env, modern_params, tool_payload

EXAMPLES = ROOT / "examples"
PHONE = "phone.json"


def cli(weave, cwd, *args, success=True):
    result = subprocess.run(
        [weave, *args], cwd=cwd, env=isolated_env(cwd), timeout=5, capture_output=True,
        text=True,
    )
    assert (result.returncode == 0) is success, result
    return result.stdout + result.stderr


def client_for(weave, cwd, *, filename=PHONE, edit=True):
    args = ["--file", filename]
    if edit:
        args.append("--allow-edit")
    else:
        args.append("--read-only")
    return StdioClient(weave, cwd, args=args)


def call(client, name, arguments=None, *, error=False, code=None):
    return check_result(client.call_tool(name, arguments or {}), error=error, code=code)


def check_result(result, *, error=False, code=None):
    assert result.get("isError", False) is error, result
    payload = tool_payload(result)
    if error:
        for field in ("code", "message", "hint"):
            assert isinstance(payload[field], str) and payload[field].strip(), payload
        if code is not None:
            assert payload["code"] == code, payload
    return payload


def listed_tools(client):
    return {tool["name"] for tool in client.request("tools/list")["tools"]}


def worksheet(client):
    result = call(client, "weave_workflow")
    assert result["valid"] is True, result
    assert result["base"] and isinstance(result["base"], str), result
    assert "git diff --staged" not in json.dumps(result), result
    assert "Review the staged diff for correctness" not in json.dumps(result), result
    return result


def proposal(client, base, patch, placed=("codex", "pi")):
    result = call(client, "weave_propose", {"base": base, **patch})
    assert result["base"] == base and result["valid"] is True, result
    assert result["proposal"] and isinstance(result["proposal"], str), result
    assert result["diff"]["added_nodes"] == [node["id"] for node in patch["add_nodes"]], result
    assert result["diff"]["added_edges"] == patch["connect"], result
    assert result["diff"]["placed"] == list(placed), result
    return result["proposal"]


def apply(client, identifier, *, error=False, code=None):
    return call(client, "weave_apply", {"proposal": identifier}, error=error, code=code)


def patch_for(phone, review):
    assert review["nodes"][:len(phone["nodes"])] == phone["nodes"]
    assert review["edges"][:len(phone["edges"])] == phone["edges"]
    return {
        "add_nodes": review["nodes"][len(phone["nodes"]):],
        "connect": review["edges"][len(phone["edges"]):],
    }


def layout_oracle(weave, cwd, graph):
    expected = cwd / "oracle.json"
    expected.write_text(json.dumps(graph, ensure_ascii=False), encoding="utf-8")
    cli(weave, cwd, "layout", expected.name)
    return expected.read_bytes()


def check_read_only(weave, cwd, selected, exact):
    with StdioClient(weave, cwd, args=["--read-only"]) as client:
        client.discover()
        assert not listed_tools(client) & {"weave_workflow", "weave_propose", "weave_apply"}
    with client_for(weave, cwd, edit=False) as client:
        client.discover()
        assert "weave_workflow" in listed_tools(client)
        assert not listed_tools(client) & {"weave_propose", "weave_apply"}
        assert [node["id"] for node in worksheet(client)["nodes"]] == ["diff", "claude"]
        for name in ("weave_propose", "weave_apply"):
            client.expect_error("tools/call", {"name": name, "arguments": {}}, -32602)
    assert selected.read_bytes() == exact


def check_handoff(weave, cwd):
    selected = cwd / PHONE
    shutil.copyfile(EXAMPLES / PHONE, selected)
    selected.chmod(0o640)
    exact = selected.read_bytes()
    phone = json.loads(exact)
    review = json.loads((EXAMPLES / "review.json").read_bytes())
    patch = patch_for(phone, review)
    expected = layout_oracle(weave, cwd, review)
    check_read_only(weave, cwd, selected, exact)

    with client_for(weave, cwd) as client:
        client.discover()
        assert {"weave_workflow", "weave_propose", "weave_apply"} <= listed_tools(client)
        base = worksheet(client)["base"]
        assert base == worksheet(client)["base"]
        identifier = proposal(client, base, patch)
        assert selected.read_bytes() == exact, "Preview wrote to the selected file"
        apply(client, identifier, error=True)
        review_output = cli(weave, cwd, "approve", identifier)
        for item in ("codex", "pi", "claude"):
            assert item in review_output, review_output
        apply(client, identifier, error=True)
        assert selected.read_bytes() == exact, "Review alone replaced the file"

        altered = json.loads(json.dumps(patch))
        altered["add_nodes"][0]["task"]["prompt"] = "Check the changed test case only."
        other_identifier = proposal(client, base, altered)
        assert other_identifier != identifier
        cli(weave, cwd, "approve", other_identifier, "--yes")
        cli(weave, cwd, "approve", other_identifier, "--revoke")
        apply(client, other_identifier, error=True)
        cli(weave, cwd, "approve", other_identifier, "--yes", success=False)
        cli(weave, cwd, "approve", identifier, "--yes")
        apply(client, other_identifier, error=True)
        call(client, "weave_apply", {"proposal": identifier, **altered}, error=True)
        assert selected.read_bytes() == exact, "An unapproved edit replaced the file"

        # Spend the same approved proposal from two independently started MCP
        # processes. Both requests are sent before either result is read.
        with client_for(weave, cwd) as peer:
            peer.discover()
            assert worksheet(peer)["base"] == base
            params = {"name": "weave_apply", "arguments": {"proposal": identifier}}
            requests = [
                (owner, owner.send_request("tools/call", params)) for owner in (client, peer)
            ]
            results = []
            for owner, request_id in requests:
                response = owner.receive()
                assert response["id"] == request_id and "error" not in response, response
                assert response["result"]["resultType"] == "complete", response
                results.append(response["result"])
            winners = [item for item in results if item.get("isError", False) is False]
            losers = [item for item in results if item.get("isError") is True]
            assert len(winners) == len(losers) == 1, results
            updated = check_result(winners[0])
            check_result(losers[0], error=True)
            assert updated["applied"] is True and updated["base"] != base, updated
            assert worksheet(peer)["base"] == updated["base"]
            apply(client, identifier, error=True)
            assert selected.read_bytes() == expected
            assert stat.S_IMODE(selected.stat().st_mode) == 0o640


def check_rebase(weave, cwd):
    selected = cwd / PHONE
    shutil.copyfile(EXAMPLES / PHONE, selected)
    exact = selected.read_bytes()
    phone = json.loads(exact)
    review = json.loads((EXAMPLES / "review.json").read_bytes())
    patch = patch_for(phone, review)
    with client_for(weave, cwd) as client:
        client.discover()
        base = worksheet(client)["base"]
        identifier = proposal(client, base, patch)
        cli(weave, cwd, "approve", identifier, "--yes")

        reformatted = json.dumps(phone, separators=(",", ":")).encode("utf-8")
        assert reformatted != exact and json.loads(reformatted) == phone
        selected.write_bytes(reformatted)
        apply(client, identifier, error=True, code="stale_base")
        assert selected.read_bytes() == reformatted
        cli(weave, cwd, "approve", identifier, "--yes", success=False)
        call(client, "weave_propose", {"base": base, **patch}, error=True)
        rebased = worksheet(client)["base"]
        assert rebased != base
        next_identifier = proposal(client, rebased, patch)
        assert next_identifier != identifier
        cli(weave, cwd, "approve", next_identifier, "--yes")

        # The human saves a moved card, a preset, and a wired pair. The unset
        # note position and the two new cards should be the only placements.
        phone["nodes"][0]["position"] = {"x": -7, "y": 1}
        phone["definitions"] = {"human_note": {"kind": "text_input", "value": "Café 🧵"}}
        phone["nodes"].extend([
            {"id": "note", "task": {"use": "human_note"}},
            {"id": "display", "task": {"kind": "text_output"}, "position": {"x": -25, "y": -5}},
        ])
        phone["edges"].append({"from": "note.out", "to": "display.in"})
        human = json.dumps(phone, indent=2, ensure_ascii=False).encode("utf-8")
        human_save = cwd / "human-save.json"
        human_save.write_bytes(human)
        human_save.replace(selected)
        apply(client, next_identifier, error=True, code="stale_base")
        assert selected.read_bytes() == human
        latest = worksheet(client)["base"]
        assert latest not in (base, rebased)
        final = proposal(client, latest, patch, placed=("note", "codex", "pi"))
        assert final not in (identifier, next_identifier)
        assert selected.read_bytes() == human, "Rebased preview overwrote the human save"

        expected = layout_oracle(weave, cwd, {
            **phone,
            "nodes": phone["nodes"] + patch["add_nodes"],
            "edges": phone["edges"] + patch["connect"],
        })
        cli(weave, cwd, "approve", final, "--yes")
        outcome = apply(client, final)
        assert outcome["applied"] is True
        assert outcome["base"] == worksheet(client)["base"] != latest
        assert selected.read_bytes() == expected


def assert_selection_denied(weave, cwd, filename):
    rejected_at_startup = False
    try:
        with client_for(weave, cwd, filename=filename) as client:
            try:
                client.discover()
            except AssertionError:
                rejected_at_startup = client.process.wait(timeout=5) == 2
                raise
            call(client, "weave_workflow", error=True)
    except AssertionError:
        if not rejected_at_startup:
            raise


def check_file_scope(weave, cwd):
    selected = cwd / PHONE
    shutil.copyfile(EXAMPLES / PHONE, selected)
    exact = selected.read_bytes()
    distant = cwd.parent / "outside.json"
    distant.write_bytes(exact)
    hard_target = cwd.parent / "outside-hard.json"
    hard_target.write_bytes(exact)
    nested = cwd / "nested"
    nested.mkdir()
    (nested / PHONE).write_bytes(exact)
    (cwd / "alias-sym.json").symlink_to(distant)
    os.link(hard_target, cwd / "alias-hard.json")
    for filename in (
        "nested", "nested/" + PHONE, "../outside.json", str(selected), "nested/../" + PHONE,
        "alias-sym.json", "alias-hard.json",
    ):
        assert_selection_denied(weave, cwd, filename)
    for path in (selected, distant, hard_target, nested / PHONE):
        assert path.read_bytes() == exact

    phone = json.loads(exact)
    patch = patch_for(phone, json.loads((EXAMPLES / "review.json").read_bytes()))
    for kind in ("symlink", "hardlink"):
        swapped = cwd / kind
        swapped.mkdir()
        selected = swapped / PHONE
        selected.write_bytes(exact)
        with client_for(weave, swapped) as client:
            client.discover()
            identifier = proposal(client, worksheet(client)["base"], patch)
            cli(weave, swapped, "approve", identifier, "--yes")
            selected.unlink()
            if kind == "symlink":
                selected.symlink_to(distant)
            else:
                os.link(hard_target, selected)
            before = selected.lstat()
            call(client, "weave_workflow", error=True)
            apply(client, identifier, error=True)
            after = selected.lstat()
            assert (after.st_ino, after.st_mode) == (before.st_ino, before.st_mode)
            assert distant.read_bytes() == hard_target.read_bytes() == exact


def check_exact_literals(weave, cwd):
    selected = cwd / PHONE
    shutil.copyfile(EXAMPLES / PHONE, selected)
    untouched = selected.read_bytes()
    # Both objects are valid v1 inputs. The envelope must not silently coerce
    # an ordinary key to a number or count the RPC against literal depth.
    literals = [
        '{"$serde_json::private::Number":"hello","kind":"hi"}',
        '{"nodes":' + "[" * 121 + "1E400" + "]" * 121 + "}",
        '{"precise":-0.123456789012345678901234567890,"large":18446744073709551617}',
    ]
    with client_for(weave, cwd) as client:
        client.discover()
        for index, literal in enumerate(literals):
            key = "exact" + str(index)
            base = worksheet(client)["base"]
            args = {"base": base, "add_nodes": [{
                "id": key, "task": {"kind": "json_input", "value": "REPLACE"},
            }], "connect": []}
            envelope = json.dumps({
                "jsonrpc": "2.0", "method": "tools/call", "id": "precise",
                "params": modern_params({"name": "weave_propose", "arguments": args}),
            }).replace('"REPLACE"', literal)
            client.send_raw((envelope + "\n").encode())
            response = client.receive()
            assert response.get("id") == "precise" and "result" in response, response
            payload = check_result(response["result"])
            review = cli(weave, cwd, "approve", payload["proposal"])
            assert literal in review, review
            assert selected.read_bytes() == untouched
            cli(weave, cwd, "approve", payload["proposal"], "--yes")
            apply(client, payload["proposal"])
            untouched = selected.read_bytes()
            assert literal.encode() in untouched
            cli(weave, cwd, "validate", PHONE)


def check_cancel_before_admission(weave, cwd):
    selected = cwd / PHONE
    shutil.copyfile(EXAMPLES / PHONE, selected)
    exact = selected.read_bytes()
    patch = patch_for(json.loads(exact), json.loads((EXAMPLES / "review.json").read_bytes()))
    with client_for(weave, cwd) as client:
        client.discover()
        identifier = proposal(client, worksheet(client)["base"], patch)
        cli(weave, cwd, "approve", identifier, "--yes")
        guard = os.open(cwd / "state/mcp-approvals", os.O_RDONLY)
        try:
            # Delay loading the approval until the control plane has accepted
            # cancellation. A later ping is an ordering barrier over stdin.
            fcntl.flock(guard, fcntl.LOCK_EX)
            request = client.send_request("tools/call", {
                "name": "weave_apply", "arguments": {"proposal": identifier},
            })
            client.cancel(request)
            assert "tools" in client.request("tools/list")
        finally:
            os.close(guard)
        # EOF waits for the worker to stop. It must not silently publish.
    assert selected.read_bytes() == exact, "A cancelled request wrote the workflow"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve()
    with tempfile.TemporaryDirectory(prefix="weave-mcp-edit-") as directory:
        root = Path(directory)
        for check in (check_handoff, check_rebase, check_file_scope,
                      check_exact_literals, check_cancel_before_admission):
            cwd = root / check.__name__
            cwd.mkdir()
            check(weave, cwd)
    print("PASS MCP coauthoring, approval, rebase and file scope")


if __name__ == "__main__":
    main()
