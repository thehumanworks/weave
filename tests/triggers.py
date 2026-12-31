"""A stored trigger is configuration. Preview, MCP inspection and manual runs stay inert."""

import argparse
import datetime as dt
import json
from pathlib import Path
import subprocess
import tempfile

from jsonschema import Draft202012Validator
from mcp_stdio import StdioClient, isolated_env, tool_payload


def fixture():
    return {
        "version": 1,
        "triggers": [
            {"id":"weekday", "kind":"schedule", "cron":"15 7 * * 1-5", "input":"event"},
            {"id":"inbox", "kind":"webhook", "input":"event"},
        ],
        "nodes": [
            {"id":"event", "task":{"kind":"json_input","value":{"body":{"ticket":5}}}},
            {"id":"record", "task":{"kind":"shell", "command":"tee launched", "inputs":{"data":"json"}, "output":"json"}},
        ],
        "edges": [{"from":"event.out","to":"record.data"}],
    }


def check(weave, cwd):
    env = isolated_env(cwd)
    def invoke(*args, code=0):
        proc = subprocess.run([weave, *args], cwd=cwd, env=env, capture_output=True, timeout=10)
        assert proc.returncode == code, (args, proc.returncode, proc.stdout[:512], proc.stderr[:512])
        return proc

    file = cwd / "triggers.json"
    original = json.dumps(fixture(), indent=2).encode()
    file.write_bytes(original)
    preview = json.loads(invoke("triggers", file, "--json").stdout)
    day, hook = preview["triggers"]
    assert hook["route"] == "/hooks/inbox" and "next_utc" not in hook
    assert day["cron"] == "15 7 * * 1-5" and day["input"] == hook["input"] == "event"
    now = dt.datetime.fromtimestamp(60 * preview["as_of_minute"], tz=dt.timezone.utc)
    expected = []
    next_day = now.replace(hour=7, minute=15)
    while len(expected) < 3:
        if next_day > now and next_day.weekday() < 5:
            expected.append(next_day.strftime("%Y-%m-%d %H:%M UTC"))
        next_day += dt.timedelta(days=1)
    assert day["next_utc"] == expected, day
    plain = invoke("triggers", file).stdout.decode()
    for phrase in ("UTC", "POST /hooks/inbox", "event", "foreground", *expected):
        assert phrase in plain, (phrase, plain)
    assert "tee launched" not in plain and "ticket" not in plain
    schema = Draft202012Validator(json.loads(invoke("schema").stdout))
    schema.validate(fixture())
    invoke("validate", file)
    assert not (cwd / "state").exists()
    with StdioClient(weave, cwd) as client:
        client.discover()
        args = {"document":original.decode()}
        result = client.call_tool("weave_inspect", args)
        assert not result["isError"], result
        graph = tool_payload(result)
        assert graph["triggers"] == fixture()["triggers"] and "ticket" not in str(graph)
        assert "tee launched" not in str(graph)
        for field, value in [
            ("cron", "1 2 31 2 *"), ("cron","* * *"), ("cron", "0 9 1 * 2"),
            ("cron","* private-value * * *"), ("input", "missing"),
            ("input", "record"), ("id","inbox"), ("id","bad/name"),
        ]:
            graph = fixture()
            graph["triggers"][0][field] = value
            text = json.dumps(graph)
            file.write_text(text)
            invoke("validate", file, code=2)
            result = client.call_tool("weave_validate", {"document": text})
            assert result["isError"], result
            problem = tool_payload(result)["diagnostics"][0]
            assert problem["code"] == "invalid_trigger" and problem["field"] == field, problem
            assert problem["hint"] and "private-value" not in str(problem)
            assert not (cwd / "launched").exists()
    file.write_bytes(original)
    invoke("layout", file)
    assert json.loads(file.read_bytes())["triggers"] == fixture()["triggers"]
    assert json.loads(invoke("runs", "--json").stdout) == []
    report = json.loads(invoke("run", file, "--json").stdout)
    assert json.loads((cwd / "launched").read_bytes()) == {"body":{"ticket":5}}
    assert "trigger" not in report
    assert len(json.loads(invoke("runs","--json").stdout)) == 1
    print("PASS trigger schema, next UTC calendar dates, inert CLI/MCP previews and manual sample")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    with tempfile.TemporaryDirectory() as temp:
        check(parser.parse_args().weave.resolve(strict=True), Path(temp))
