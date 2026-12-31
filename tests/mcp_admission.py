"""Refuse copied grants and repairs whose journal view changed at the same revision."""

import argparse
import json
import shutil
import tempfile
from pathlib import Path

from mcp_operations import DETAILS, EXECUTE, PHONE, RECOVERY, cli, client_for, run_preview, tool
from mcp_stdio import tool_payload

JOURNAL = ("weave.sqlite3", "weave.sqlite3-wal", "weave.sqlite3-shm")


def workflow(cwd):
    nodes = [
        {
            "id": name,
            "task": {
                "kind": "shell",
                "command": f"printf '{name} ' >> marker; test -f {name}",
            },
        }
        for name in ("left", "right")
    ]
    (cwd / PHONE).write_text(json.dumps({"version": 1, "nodes": nodes, "edges": []}))


def run(weave, cwd, state):
    return cli(weave, cwd, state, "run", PHONE, "--json", code=1, structured=True)


def repair(weave, cwd, state, previous):
    return cli(
        weave, cwd, state, "retry", previous["run_id"], "--revision", str(previous["revision"]),
        "--json", code=1, structured=True,
    )


def retry_preview(client, saved):
    return tool(client, RECOVERY, {
        "run_id": saved["run_id"],
        "revision": saved["revision"],
        "action": "retry",
    })


def outcome(view):
    return {step["id"]: step["status"] for step in view["steps"]}


def local_outcome(view):
    return {name: node["status"] for name, node in view["nodes"].items()}


def restore_journal(source, destination):
    # All clients are stopped. Copy SQLite state only, leaving the original
    # state directory and the approved proposal at their original identities.
    for name in JOURNAL:
        previous = source / name
        current = destination / name
        if previous.exists():
            shutil.copy2(previous, current)
        else:
            current.unlink(missing_ok=True)


def require_denial(weave, cwd, state, identifier, reason):
    with client_for(weave, cwd, state, run=True, history=True) as client:
        client.discover()
        result = client.call_tool(EXECUTE, {"proposal": identifier})
    marker = cwd / "marker"
    assert not marker.exists(), f"{reason} ran {marker.read_text().strip()}"
    rejection = tool_payload(result)
    assert result.get("isError") is True and "run_id" not in rejection, (reason, rejection)
    assert rejection.get("code") and rejection.get("hint"), rejection


def check_restored_revision(weave, root):
    cwd, original, branch = root / "work", root / "original", root / "branch"
    cwd.mkdir()
    workflow(cwd)
    first = run(weave, cwd, original)
    assert local_outcome(first) == {"left": "failed", "right": "failed"}, first
    shutil.copytree(original, branch)

    (cwd / "left").touch()
    approved_view = repair(weave, cwd, original, first)
    (cwd / "left").unlink()
    (cwd / "right").touch()
    restored_view = repair(weave, cwd, branch, first)
    (cwd / "right").unlink()
    assert approved_view["run_id"] == restored_view["run_id"] == first["run_id"]
    assert approved_view["revision"] == restored_view["revision"] > first["revision"]
    assert approved_view["status"] == restored_view["status"] == "failed"
    assert local_outcome(approved_view) == {"left": "succeeded", "right": "failed"}
    assert local_outcome(restored_view) == {"left": "failed", "right": "succeeded"}

    with client_for(weave, cwd, original, history=True, run=True) as client:
        client.discover()
        proposal = retry_preview(client, approved_view)
        assert proposal["execute"] == ["right"] and proposal["kept"] == ["left"], proposal
        identifier = proposal["proposal"]
        review = cli(weave, cwd, original, "approve", identifier, "--yes")
        assert "Run right  " in review and "Run left  " not in review, review

    (cwd / "marker").unlink()
    restore_journal(branch, original)
    with client_for(weave, cwd, original, history=True, run=True) as client:
        client.discover()
        before = tool(client, DETAILS, {"run_id": first["run_id"]})
        assert before["revision"] == restored_view["revision"]
        assert outcome(before) == local_outcome(restored_view), before
    require_denial(
        weave, cwd, original, identifier,
        f"Approval for right at revision {approved_view['revision']} after replacing the journal",
    )


def check_copied_grant(weave, root, *, recovery):
    cwd, original, copy = root / "work", root / "original", root / "copy"
    cwd.mkdir()
    workflow(cwd)
    (cwd / "left").touch()
    if recovery:
        saved = run(weave, cwd, original)
        assert local_outcome(saved) == {"left": "succeeded", "right": "failed"}, saved
        (cwd / "marker").unlink()
    (cwd / "right").touch()
    with client_for(weave, cwd, original, history=True, run=True) as client:
        client.discover()
        preview = retry_preview(client, saved) if recovery else run_preview(client)
        identifier = preview["proposal"]
        cli(weave, cwd, original, "approve", identifier, "--yes")
    shutil.copytree(original, copy)
    action = "repair" if recovery else "new run"
    require_denial(weave, cwd, copy, identifier, f"Copied {action} approval")

    # Refusing the cloned copy must leave the reviewed original usable.
    with client_for(weave, cwd, original, history=True, run=True) as client:
        client.discover()
        result = tool(client, EXECUTE, {"proposal": identifier})
        assert result["status"] == "succeeded", result
        if recovery:
            assert result["run_id"] == saved["run_id"], result
    observed = (cwd / "marker").read_text().split()
    assert sorted(observed) == (["right"] if recovery else ["left", "right"]), observed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve()
    with tempfile.TemporaryDirectory(prefix="weave-mcp-admission-") as directory:
        root = Path(directory)
        for name in ("restored-revision", "copied-run", "copied-repair"):
            location = root / name
            location.mkdir()
            if name == "restored-revision":
                check_restored_revision(weave, location)
            else:
                check_copied_grant(weave, location, recovery=name == "copied-repair")
    print("PASS MCP admission against copied grants and a restored revision")


if __name__ == "__main__":
    main()
