"""Inspect the same bindings that the scheduler will use, without exposing commands."""
import argparse
import json
from pathlib import Path
import tempfile

from mcp_stdio import StdioClient, tool_payload

EXAMPLES = Path(__file__).resolve().parents[1] / "examples"


def main(weave):
    with tempfile.TemporaryDirectory() as temp, StdioClient(weave, Path(temp)) as client:
        client.discover()

        def inspect(name, **kwargs):
            text = (EXAMPLES / f"{name}.json").read_text()
            result = client.call_tool("weave_inspect", {"document": text, **kwargs})
            assert not result["isError"], result
            view = tool_payload(result)
            assert view["valid"] and view["draft"] and view["preflight"] == "not_checked"
            assert "git diff --staged" not in json.dumps(view)
            assert "Review the staged diff" not in json.dumps(view)
            return view

        def problem(document, code):
            text = document if isinstance(document, str) else json.dumps(document)
            result = client.call_tool("weave_validate", {"document": text})
            assert result["isError"], result
            diagnostic = tool_payload(result)["diagnostics"][0]
            assert diagnostic["code"] == code, diagnostic
            return diagnostic

        local_graph = json.loads((EXAMPLES / "local.json").read_text())
        local_graph["edges"][0]["from"] = "heading.out"
        assert problem(local_graph, "cycle")["node"] == "heading"  # combine is only downstream
        local_graph["edges"][0]["from"] = "typo.out"
        assert problem(local_graph, "unknown_source")["node"] == "typo"
        local_graph["edges"][0]["from"] = "start.out"
        local_graph["nodes"][1]["task"]["use"] = "typo"
        assert problem(local_graph, "unknown_definition")["node"] == "heading"
        local_graph["nodes"][1]["max_steps"] = 0
        assert problem(local_graph, "invalid_limit")["node"] == "heading"
        literal = (EXAMPLES / "data.json").read_text().replace('"lines": 3,', '"lines": 3, "lines": 4,')
        assert problem(literal, "duplicate_key")["line"] == 12
        repeat_graph = json.loads((EXAMPLES / "repeat.json").read_text())
        repeat_graph["loops"][0]["repeats"] = 127
        assert "256" in problem(repeat_graph, "plan_limit")["message"]
        repeat_graph["loops"][0]["repeats"] = 2
        repeat_graph["nodes"][0]["task"]["inputs"]["loop"] = "json"
        mismatch = problem(repeat_graph, "incompatible_type")
        assert (mismatch["node"], mismatch["port"]) == ("draft", "loop")
        client.send({"jsonrpc": "2.0", "id": "no-method", "params": {}})
        error = client.receive()
        assert error["error"]["code"] == -32600 and error["id"] == "no-method", error

        review = inspect("review")
        assert review["node_count"] == review["step_count"] == 4
        assert review["limits"]["expanded_steps"] == 256
        assert review["nodes"][1]["position"] == {"x": 7, "y": 8}
        steps = {step["id"]: step for step in review["steps"]}
        assert steps["diff"]["effects"] == ["shell"]
        for name in ("claude", "codex"):
            assert steps[name]["effects"] == ["agent"]
            assert steps[name]["inputs"]["diff"] == {"type": "text", "sources": ["diff.out"]}
            assert steps["pi"]["inputs"][name] == {"type": "text", "sources": [f"{name}.out"]}
        assert inspect("review", limit=1)["next_offset"] == 1
        page = inspect("review", offset=1, limit=1)
        assert page["steps"] == review["steps"][1:2] and page["nodes"] == review["nodes"][1:2]
        assert "next_offset" not in inspect("review", offset=3)
        local = inspect("local")
        assert local["step_count"] == 5 and local["node_count"] == 4
        assert local["outputs"]["heading"] == "heading/prefix"
        assert any(step["id"] == "heading/upper" for step in local["steps"])
        repeat = inspect("repeat")
        assert repeat["step_count"] == 7
        assert repeat["steps"][0]["inputs"] and repeat["steps"][0]["repeat"] == "internal"
        assert repeat["steps"][-2]["repeat"] == "final_end"
        loop = inspect("loop")
        assert any(step["may_skip"] for step in loop["steps"])
        assert any(step.get("last_feedback") for step in loop["steps"])
        assert any("provider" in step["effects"] for step in inspect("decision")["steps"])
        files = inspect("files")
        assert any("read_file" in step["effects"] for step in files["steps"])
        assert any("write_file" in step["effects"] for step in files["steps"])
        assert not (Path(temp) / "weave-review-copy.png").exists()
        print("PASS MCP graph, named inputs, expansion, limits, effects and pagination")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--weave", type=Path, required=True)
    main(parser.parse_args().weave.resolve())
