"""Exercise Weave's MCP server over real subprocess pipes with the stdlib."""

import argparse
import json
import os
import select
import shlex
import shutil
import subprocess
import tempfile
from pathlib import Path
from time import monotonic

ROOT = Path(__file__).resolve().parents[1]
MODERN = "2026-07-28"
LEGACY = "2025-11-25"
LEGACY_JUNE = "2025-06-18"
MCP = "io.modelcontextprotocol/"
CLIENT_INFO = {"name": "weave-stdio-test", "version": "1.0"}
ERROR_SENTINEL = "client-supplied-error-sentinel"
MAX_DOCUMENT = 256 * 1024
MAX_FRAME = 2 * 1024 * 1024


def isolated_env(cwd):
    return {
        "HOME": str(cwd),
        "PATH": "/usr/bin:/bin",
        "WEAVE_STATE_DIR": str(Path(cwd) / "state"),
    }


def modern_params(params=None, version=MODERN):
    params = params or {}
    return {
        **params,
        "_meta": {
            MCP + "protocolVersion": version,
            MCP + "clientCapabilities": {},
            MCP + "clientInfo": CLIENT_INFO,
            **params.get("_meta", {}),
        },
    }


class StdioClient:
    """Drive a subprocess without a TTY, inherited credentials, or an MCP SDK."""

    def __init__(self, weave, cwd, env=None, timeout=5, *, args=()):
        self.argv = [Path(weave).resolve(), "mcp", *args]
        self.cwd = cwd
        self.env = isolated_env(cwd) if env is None else env
        self.timeout = timeout
        self.protocol_version = None
        self.next_id = 1
        self.buffer = bytearray()
        self.cancelled = set()

    def __enter__(self):
        self.stderr = tempfile.TemporaryFile()
        try:
            self.process = subprocess.Popen(
                self.argv, cwd=self.cwd, env=self.env, bufsize=0,
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.stderr,
            )
        except BaseException:
            self.stderr.close()
            raise
        try:
            os.set_blocking(self.process.stdin.fileno(), False)
        except BaseException:
            self.__exit__(BaseException)
            raise
        return self

    def __exit__(self, exc_type, *_):
        try:
            if exc_type is None:
                self.close()
        finally:
            self.process.stdin.close()
            if self.process.poll() is None:
                self.process.terminate()
                try:
                    self.process.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait(timeout=1)
            self.process.stdout.close()
            self.stderr.close()

    def _failure(self, message):
        fd = self.stderr.fileno()
        size = os.fstat(fd).st_size
        logs = os.pread(fd, min(size, 2048), max(0, size - 2048)).decode(
            "utf-8", errors="replace"
        )
        return AssertionError(
            f"{message} (exit={self.process.poll()!r}, stderr tail={logs!r})"
        )

    def send_raw(self, data):
        pipe = self.process.stdin.fileno()
        deadline = monotonic() + self.timeout
        remaining = memoryview(data)
        while remaining:
            timeout = deadline - monotonic()
            if timeout <= 0 or not select.select([], [pipe], [], timeout)[1]:
                raise self._failure("Timed out writing MCP stdin")
            try:
                written = os.write(pipe, remaining)
            except BlockingIOError:
                continue
            except BrokenPipeError as error:
                raise self._failure("MCP server closed stdin") from error
            remaining = remaining[written:]

    def send(self, message):
        data = json.dumps(message, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
        self.send_raw(data.encode("utf-8") + b"\n")

    def _read_line(self, deadline):
        pipe = self.process.stdout.fileno()
        while True:
            end = self.buffer.find(b"\n")
            if end >= 0:
                line = bytes(self.buffer[:end])
                del self.buffer[:end + 1]
                return line
            timeout = deadline - monotonic()
            if timeout <= 0 or not select.select([pipe], [], [], timeout)[0]:
                raise TimeoutError("Timed out reading MCP stdout")
            chunk = os.read(pipe, 65536)
            if not chunk:
                if self.buffer:
                    raise self._failure(f"Unterminated MCP frame: {self.buffer[:160]!r}")
                return None
            self.buffer.extend(chunk)

    def _receive(self, deadline):
        line = self._read_line(deadline)
        if line is None:
            return None
        try:
            message = json.loads(line.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise self._failure(f"Non-JSON data on MCP stdout: {line[:160]!r}") from error
        assert isinstance(message, dict) and message.get("jsonrpc") == "2.0", message
        return message

    def receive(self, timeout=None):
        """Read one stdout message in wire order, including any notifications."""
        deadline = monotonic() + (self.timeout if timeout is None else timeout)
        message = self._receive(deadline)
        if message is None:
            raise self._failure("MCP server closed stdout before replying")
        return message

    def send_request(self, method, params=None, *, request_id=None):
        if request_id is None:
            request_id = self.next_id
            self.next_id += 1
        if self.protocol_version == MODERN:
            params = modern_params(params)
        message = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            message["params"] = params
        self.send(message)
        return request_id

    def notify(self, method, params=None):
        message = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        self.send(message)

    def cancel(self, request_id):
        self.cancelled.add(request_id)
        self.notify("notifications/cancelled", {"requestId": request_id})

    def _response(self, request_id):
        # A completed request may race cancellation. Other unexpected replies
        # can indicate that a notification incorrectly received a response.
        deadline = monotonic() + self.timeout
        while True:
            try:
                message = self.receive(max(0, deadline - monotonic()))
            except TimeoutError as error:
                raise self._failure(f"Timed out waiting for MCP reply {request_id!r}") from error
            if message.get("id") not in self.cancelled:
                break
        received_id = message.get("id")
        assert type(received_id) is type(request_id) and received_id == request_id, message
        assert ("result" in message) != ("error" in message), message
        assert "method" not in message, message
        return message

    def request(self, method, params=None, *, request_id=None):
        request_id = self.send_request(method, params, request_id=request_id)
        response = self._response(request_id)
        assert "result" in response, response
        result = response["result"]
        assert isinstance(result, dict), response
        if self.protocol_version == MODERN:
            assert result.get("resultType") == "complete", response
        return result

    def expect_error(self, method, params, code):
        request_id = self.send_request(method, params)
        return error_result(self._response(request_id), code)

    def discover(self):
        self.protocol_version = MODERN
        return self.request("server/discover", request_id="discover")

    def initialize(self, version=LEGACY):
        result = self.request("initialize", {
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": CLIENT_INFO,
        })
        self.protocol_version = result["protocolVersion"]
        self.notify("notifications/initialized")
        return result

    def call_tool(self, name, arguments=None):
        params = {"name": name}
        if arguments is not None:
            params["arguments"] = arguments
        return self.request("tools/call", params)

    def close(self):
        """Require a clean exit on EOF and detect any unsolicited final output."""
        self.process.stdin.close()
        deadline = monotonic() + self.timeout
        try:
            while True:
                message = self._receive(deadline)
                if message is None:
                    break
                assert message.get("id") in self.cancelled, message
            status = self.process.wait(timeout=max(0, deadline - monotonic()))
        except (TimeoutError, subprocess.TimeoutExpired) as error:
            raise self._failure("MCP server did not exit after stdin EOF") from error
        if status != 0:
            raise self._failure("MCP server exited unsuccessfully")


def error_result(response, code):
    assert "result" not in response, response
    error = response["error"]
    assert error["code"] == code and error["message"], response
    assert ERROR_SENTINEL not in json.dumps(error), error
    return error


def tool_payload(result):
    """Read the legacy text block and check it matches the structured result."""
    texts = [block["text"] for block in result["content"] if block["type"] == "text"]
    assert len(texts) == 1, result
    payload = json.loads(texts[0])
    assert isinstance(payload, dict) and payload == result["structuredContent"], result
    return payload


def cache_hints(result):
    assert type(result.get("ttlMs")) in (int, float) and result["ttlMs"] >= 0, result
    assert result.get("cacheScope") in ("public", "private"), result


def identity(info):
    assert info["name"] == "weave" and isinstance(info["version"], str) and info["version"], info


def check_discovery(result):
    assert {MODERN, LEGACY, LEGACY_JUNE} <= set(result["supportedVersions"]), result
    identity(result["_meta"][MCP + "serverInfo"])
    assert isinstance(result["capabilities"]["tools"], dict), result
    cache_hints(result)


def check_tools(client):
    result = client.request("tools/list")
    if client.protocol_version == MODERN:
        cache_hints(result)
        identity(result["_meta"][MCP + "serverInfo"])
    tools = {tool["name"]: tool for tool in result["tools"]}
    assert len(tools) == len(result["tools"]), result
    for name in ("weave_schema", "weave_validate"):
        tool = tools[name]
        assert tool["description"] and tool["inputSchema"]["type"] == "object", tool
        assert tool["annotations"]["readOnlyHint"] is True, tool
    schema = tools["weave_validate"]["inputSchema"]
    assert "document" in schema["required"], schema
    assert schema["properties"]["document"]["type"] == "string", schema


def check_schema(client, expected):
    result = client.call_tool("weave_schema", {})
    assert not result.get("isError"), result
    assert tool_payload(result)["schema"] == expected


def sentinel_graph(marker):
    return {
        "version": 1,
        "nodes": [
            {
                "id": "side_effect",
                "task": {
                    "kind": "shell",
                    "command": f"printf ran > {shlex.quote(str(marker))}",
                },
            },
            {"id": "say", "task": {"kind": "text_input", "value": "Tissé 🧵\n"}},
            {"id": "display", "task": {"kind": "text_output"}},
        ],
        "edges": [{"from": "say.out", "to": "display.in"}],
    }


def check_diagnostic(entry):
    for field in ("code", "message", "hint"):
        assert isinstance(entry.get(field), str) and entry[field].strip(), entry
    assert ERROR_SENTINEL not in json.dumps(entry), entry


def validation(client, document, *, draft, valid, code=None, port=None):
    result = client.call_tool("weave_validate", {"document": document})
    assert result.get("isError", False) is (not valid), result
    outcome = tool_payload(result)
    assert outcome["valid"] is valid and outcome["draft"] is draft, outcome
    assert outcome["preflight"] == "not_checked", outcome
    diagnostics = outcome["diagnostics"]
    if valid:
        assert diagnostics == [], outcome
    else:
        assert diagnostics, outcome
        for entry in diagnostics:
            check_diagnostic(entry)
        assert any(
            entry["code"] == code
            and (port is None or (entry.get("node"), entry.get("port")) == ("display", port))
            for entry in diagnostics
        ), outcome


def check_calls(client):
    client.expect_error(f"test/{ERROR_SENTINEL}", {}, -32601)
    client.expect_error("tools/call", {}, -32602)
    client.expect_error("tools/call", {"name": ERROR_SENTINEL}, -32602)
    client.expect_error("tools/call", {"name": "weave_validate", "arguments": []}, -32602)
    for arguments in ({}, {"document": {}}, {"document": "{}", ERROR_SENTINEL: "example.json"}):
        result = client.call_tool("weave_validate", arguments)
        assert result.get("isError") is True, result
        error = tool_payload(result)
        check_diagnostic(error)
        assert error["code"] == "invalid_arguments", error


def check_invalid_workflows(client, marker):
    reserved = sentinel_graph(marker)
    reserved["nodes"][1]["id"] = "input"
    reserved["edges"][0]["from"] = "input.out"
    for name in ("weave_create", "weave_validate"):
        result = client.call_tool(name, {"document": json.dumps(reserved)})
        assert result["isError"] and "proposal" not in tool_payload(result), result
        issue = tool_payload(result)["diagnostics"][0]
        assert issue["code"] == "reserved_node" and issue["node"] == "input", issue
        assert "rename" in issue["hint"].lower() and "wire" in issue["hint"].lower(), issue
    graph = sentinel_graph(marker)
    graph["edges"][0]["to"] = "display.typo"
    validation(client, json.dumps(graph), draft=False, valid=False, code="unknown_input", port="typo")
    graph["edges"][0]["to"] = "display.in"
    graph["nodes"][1]["task"] = {"kind": "json_input", "value": {"ink": "blue"}}
    validation(client, json.dumps(graph), draft=False, valid=False, code="incompatible_type", port="in")
    graph["edges"].clear()
    validation(client, json.dumps(graph), draft=True, valid=False, code="missing_input", port="in")
    malformed = '{"version":1,"' + ERROR_SENTINEL + '":'
    validation(client, malformed, draft=False, valid=False, code="invalid_json")

    # Duplicate keys inside literal data can disappear when clients decode the
    # workflow first. Here only the JSON-RPC envelope is encoded by the client.
    duplicate = """{
        "version": 1,
        "nodes": [{"id": "seed", "task": {
            "kind": "json_input", "value": {"TOKEN": 1, "TOKEN": 2}
        }}],
        "edges": []
    }""".replace("TOKEN", ERROR_SENTINEL)
    validation(client, duplicate, draft=False, valid=False, code="duplicate_key")
    assert not marker.exists(), "Validation ran a shell node"


def check_document_limit(client, document):
    at_limit = document + " " * (MAX_DOCUMENT - len(document.encode("utf-8")))
    validation(client, at_limit, draft=True, valid=True)
    result = client.call_tool("weave_validate", {"document": at_limit + " "})
    assert result.get("isError") is True, result
    error = tool_payload(result)
    check_diagnostic(error)
    assert error["code"] == "document_limit", error


def check_malformed_frames(client):
    token = ERROR_SENTINEL.encode("utf-8")
    duplicate_id = b'{"jsonrpc":"2.0","id":1,"id":"' + token + b'","method":"tools/list"}'
    call = json.dumps({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": modern_params({"name": "weave_validate", "arguments": {}}),
    }).encode("utf-8")
    duplicate_document = call.replace(
        b'"arguments": {}',
        b'"arguments": {"document":"{}", "document":"' + token + b'"}',
    )
    oversized = b'{"jsonrpc":"2.0","id":1,"method":"' + b"x" * MAX_FRAME + b'"}'
    for frame, code in (
        (b'{"jsonrpc":"2.0","method":"' + token, -32700),
        (b'{"jsonrpc":"2.0","method":"' + token + b'\xff"}', -32700),
        (b"[]", -32600),
        (duplicate_id, -32600),
        (duplicate_document, -32600),
        (oversized, -32600),
    ):
        client.send_raw(frame + b"\n")
        error = client.receive()
        assert error.get("id") is None, error
        error_result(error, code)
    assert "tools" in client.request("tools/list", request_id="after-malformed")


def check_cancellation(client):
    request_id = client.send_request("tools/list", request_id="cancel-list")
    client.cancel(request_id)
    client.notify("notifications/cancelled", {"requestId": "unknown"})
    client.notify("notifications/cancelled", {})
    # A reply to the first request is optional if completion raced cancellation.
    assert "tools" in client.request("tools/list", request_id="after-cancel")


def check_new_workflow(client, weave, cwd):
    # Keep the extracted-binary probe self-contained and offline. This
    # workflow contains only literal data, with no shell or provider.
    def grant(proposal):
        subprocess.run(
            [weave, "approve", proposal, "--yes"], cwd=cwd, env=client.env,
            capture_output=True, check=True, timeout=5,
        )
        return {"proposal": proposal}

    file = "greeting.json"
    document = json.dumps({"version": 1, "edges": [], "nodes": [
        {"id": "greeting", "task": {"kind": "text_input", "value": "Hi 🧵"}},
    ]})
    draft = tool_payload(client.call_tool("weave_create", {"file": file, "document": document}))
    claim = grant(draft["proposal"])
    assert not (cwd / file).exists()
    saved = tool_payload(client.call_tool("weave_apply", claim))
    assert saved["file"] == file and saved["base"] == draft["result"]
    view = tool_payload(client.call_tool("weave_workflow", {"file": file}))
    assert view["base"] == saved["base"]
    run = tool_payload(client.call_tool("weave_preview_run", {"file": file, "base": view["base"]}))
    result = tool_payload(client.call_tool("weave_execute", grant(run["proposal"])))
    assert result["file"] == file and result["status"] == "succeeded", result


def run(weave, cwd, smoke):
    env = isolated_env(cwd)
    schema = subprocess.run(
        [weave, "schema"], cwd=cwd, env=env, check=True, capture_output=True, timeout=5,
    )
    expected_schema = json.loads(schema.stdout)
    marker = cwd / "should-not-run"
    valid = json.dumps(sentinel_graph(marker), indent=2, ensure_ascii=False)
    with StdioClient(weave, cwd) as client:
        check_discovery(client.discover())
        check_tools(client)
        check_schema(client, expected_schema)
        validation(client, valid, draft=True, valid=True)
        check_new_workflow(client, weave, cwd)
    assert not marker.exists(), "Validation ran a shell node"

    with StdioClient(weave, cwd) as client:
        client.expect_error("tools/list", {}, -32602)
        check_legacy(client, LEGACY, LEGACY)
        check_schema(client, expected_schema)
        validation(client, valid, draft=True, valid=True)
        client.expect_error("initialize", {
            "protocolVersion": LEGACY, "capabilities": {}, "clientInfo": CLIENT_INFO,
        }, -32600)
    if smoke:
        return

    for requested, expected in ((LEGACY_JUNE, LEGACY_JUNE), ("1900-01-01", LEGACY)):
        with StdioClient(weave, cwd) as client:
            check_legacy(client, requested, expected)

    examples = ("local.json", "files.json")
    for name in examples:
        shutil.copyfile(ROOT / "examples" / name, cwd / name)
    with StdioClient(weave, cwd) as client:
        # Current MCP clients can invoke a method before discovery. Metadata
        # must be validated independently on every request.
        unsupported = modern_params(version="1900-01-01")
        error = client.expect_error("tools/list", unsupported, -32022)
        assert error["data"]["requested"] == "1900-01-01", error
        assert MODERN in error["data"]["supported"], error
        client.expect_error("tools/list", {"_meta": {MCP + "protocolVersion": MODERN}}, -32602)
        client.protocol_version = MODERN
        check_tools(client)
        check_calls(client)
        check_invalid_workflows(client, marker)
        check_document_limit(client, valid)
        check_malformed_frames(client)
        check_cancellation(client)
        for name in examples:
            validation(client, (cwd / name).read_text(encoding="utf-8"), draft=True, valid=True)
    assert not marker.exists(), "Validation ran a shell node"
    assert not (cwd / "weave-review-copy.png").exists(), "Validation wrote a workflow output"

    # Check EOF on a subprocess that never received a request.
    with StdioClient(weave, cwd):
        pass


def check_legacy(client, requested, expected):
    result = client.initialize(requested)
    assert result["protocolVersion"] == expected, result
    identity(result["serverInfo"])
    assert isinstance(result["capabilities"]["tools"], dict), result
    assert client.request("ping", request_id="legacy-ping") == {}
    check_tools(client)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    parser.add_argument("--smoke", action="store_true", help="check packaged binaries offline")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="weave-mcp-") as directory:
        run(args.weave.resolve(), Path(directory), args.smoke)
    print("PASS MCP stdio smoke" if args.smoke else "PASS MCP stdio acceptance")


if __name__ == "__main__":
    main()
