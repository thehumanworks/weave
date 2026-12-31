"""Coauthor triggers over stdio, without listening or running the graph.

Review the exact semantic change, reject a stale approval after a human save,
then rebase and apply once. Invalid edits leave no proposals or changed bytes.
"""

import argparse
import hashlib
import json
import tempfile
from pathlib import Path

from jsonschema import Draft202012Validator
from mcp_edit import EXAMPLES, apply, call, cli, client_for, layout_oracle, worksheet

FILE = "report.json"
HERE = (EXAMPLES / "triggers.json").read_bytes()
WEEKDAY, INBOX = json.loads(HERE)["triggers"]
MONDAY = {"kind": "schedule", "id": "weekday", "cron": "0 12 * * 1"}
NEW = {"kind": "webhook", "id": "report_ready", "input": "event"}


def invalid(client, cwd, base):
    before = (cwd / FILE).read_bytes()
    proposals = cwd / "state" / "mcp-approvals"
    for patch in [
        {},
        {"add_triggers": [["webhook", "daily"]]},
        {"add_triggers": [["schedule", "daily", "0 12 * * *"]]},
        {"update_triggers": [["webhook", "inbox"]]},
        {"update_triggers": [["schedule", "weekday", "0 12 * * *"]]},
        {"add_triggers": [NEW, NEW]},
        {"add_triggers": [INBOX]},
        {"update_triggers": [WEEKDAY]},  # unchanged
        {"update_triggers": [NEW]},  # unknown
        {"update_triggers": [MONDAY, WEEKDAY]},
        {"remove_triggers": ["absent"]},
        {"remove_triggers": ["inbox", "inbox"]},
        {"remove_triggers": ["inbox"], "add_triggers": [INBOX]},
        {"update_triggers": [MONDAY], "remove_triggers": ["weekday"]},
        {"add_triggers": [NEW], "update_triggers": [NEW]},
        {"update_triggers": [{**MONDAY, "cron": "0 0 31 2 *"}]},
        {"add_triggers": [{**NEW, "input": "missing"}]},
        {"add_triggers": [{**NEW, "input": "received"}]},
        {"add_triggers": [{**NEW, "enabled": True}]},
        {"add_triggers": [NEW], "listen": True},
        {"add_triggers": [{**NEW, "id": f"hook{i}"} for i in range(15)]},
    ]:
        result = call(client, "weave_propose", {"base": base, **patch}, error=True)
        assert "proposal" not in result and not list(proposals.glob("*")), patch
        assert (cwd / FILE).read_bytes() == before, patch


def check(weave, cwd):
    file = cwd / FILE
    file.write_bytes(HERE)
    graph = json.loads(HERE)
    with client_for(weave, cwd, filename=FILE) as client:
        client.discover()
        tools = {t["name"]: t for t in client.request("tools/list")["tools"]}
        assert "weave_execute" not in tools and "weave_listen" not in tools
        schema = tools["weave_propose"]["inputSchema"]
        fields = {"add_nodes", "connect", "add_triggers", "update_triggers", "remove_triggers"}
        assert fields <= schema["properties"].keys(), schema["properties"].keys()
        assert schema["required"] == ["base"] and not schema["additionalProperties"]
        validator = Draft202012Validator(schema)

        def inspect():
            raw = file.read_bytes()
            view = worksheet(client)
            assert view["base"] == hashlib.sha256(raw).hexdigest()
            expected = json.loads(raw).get("triggers", [])
            assert view["triggers"] == expected
            text = call(client, "weave_inspect", {"document": raw.decode()})
            assert text["triggers"] == expected and "ticket" not in json.dumps(view)
            rows = json.loads(cli(weave, cwd, "triggers", FILE, "--json"))["triggers"]
            assert [{k: v for k, v in row.items() if k not in ("next_utc", "route")}
                    for row in rows] == expected, rows
            return view["base"]

        base = inspect()
        invalid(client, cwd, base)
        patch = {"add_triggers": [NEW], "update_triggers": [MONDAY], "remove_triggers": ["inbox"]}
        args = {"base": base, **patch}
        validator.validate(args)
        draft = call(client, "weave_propose", args)
        assert draft["base"] == base and draft["valid"] and draft["preflight"] == "not_checked"
        assert draft["diff"]["added_triggers"] == [NEW]
        assert draft["diff"]["updated_triggers"] == [{"before": WEEKDAY, "after": MONDAY}]
        assert draft["diff"]["removed_triggers"] == [INBOX]
        assert not any(draft["diff"][k] for k in ("added_nodes", "added_edges", "placed", "positions"))
        old = draft["proposal"]
        review = cli(weave, cwd, "approve", old)
        for item in ("weekday", WEEKDAY["cron"], MONDAY["cron"], "inbox", "report_ready", "event"):
            assert item in review, (item, review)
        assert "No tasks run" in review and "ticket" not in review, review
        apply(client, old, error=True)
        cli(weave, cwd, "approve", old, "--yes")
        assert file.read_bytes() == HERE

        # A semantic no-op still invalidates the exact byte-level approval.
        human = HERE + b"\n"
        file.write_bytes(human)
        apply(client, old, error=True, code="stale_base")
        assert file.read_bytes() == human
        updated = inspect()
        assert updated != base
        draft2 = call(client, "weave_propose", {"base": updated, **patch})
        assert draft2["proposal"] != old and draft2["diff"] == draft["diff"]
        assert draft2["result"] == draft["result"] and file.read_bytes() == human

        def commit(preview, expected):
            # CLI layout is deliberately a byte-preserving no-op when every
            # card already has a position. Compare semantic contents there,
            # plus the preview digest against the *actual* published bytes.
            positioned = layout_oracle(weave, cwd, expected)
            proposal = preview["proposal"]
            apply(client, proposal, error=True)
            cli(weave, cwd, "approve", proposal, "--yes")
            result = apply(client, proposal)
            assert result["applied"] and result["diff"] == preview["diff"]
            exact = file.read_bytes()
            assert json.loads(exact) == json.loads(positioned)
            if preview["diff"]["placed"]:
                assert exact == positioned
            assert result["base"] == preview["result"] == inspect()
            stat = file.stat()
            apply(client, proposal, error=True)
            assert file.read_bytes() == exact and file.stat().st_ino == stat.st_ino

        graph["triggers"] = [MONDAY, NEW]
        commit(draft2, graph)

        # Add a card and refer to it from an event binding in the same edit.
        card = {"id": "payload", "task": {"kind": "json_input", "value": {"sample": 7}}}
        hook = {**INBOX, "input": "payload"}
        joint = {"base": inspect(), "add_nodes": [card], "add_triggers": [hook]}
        validator.validate(joint)
        proposal = call(client, "weave_propose", joint)
        assert proposal["diff"]["added_nodes"] == proposal["diff"]["placed"] == ["payload"]
        assert proposal["diff"]["added_triggers"] == [hook]
        assert proposal["diff"]["updated_triggers"] == proposal["diff"]["removed_triggers"] == []
        graph["nodes"].append(card)
        graph["triggers"].append(hook)
        commit(proposal, graph)

        # Removing the last definitions restores v1's absent field.
        cleared = call(client, "weave_propose", {
            "base": inspect(), "remove_triggers": [t["id"] for t in graph["triggers"]],
        })
        removed = graph.pop("triggers")
        assert cleared["diff"]["removed_triggers"] == removed
        commit(cleared, graph)
        assert "triggers" not in json.loads(file.read_bytes())
        assert not (cwd / "state/weave.sqlite3").exists()
        assert json.loads(cli(weave, cwd, "runs", "--json")) == []


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    with tempfile.TemporaryDirectory(prefix="weave-trigger-edits-") as scratch:
        check(parser.parse_args().weave.resolve(strict=True), Path(scratch))
    print("PASS MCP trigger proposals, exact approval, rebase and inert combined edits")
