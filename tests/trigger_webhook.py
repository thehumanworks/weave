"""Exercise a local webhook with Python's standard HTTP client.

A partial POST and invalid objects leave no run. Successful delivery retains
JSON spelling through the named input up to exactly 64 KiB. With no binding
the sample stays in place. Only private inspection may reveal the payload.
"""

import argparse
import http.client
import json
import os
import select
import tempfile
from contextlib import chdir, closing
from pathlib import Path
from time import monotonic

import trigger_receipts as hooks

SOURCE = (Path(__file__).resolve().parents[1] / "examples/triggers.json").read_bytes()
PREFIX = "local-delivery-"
MARK = b"private-fixture"
LIMIT = 64 * 1024


def public(raw):
    hooks.private(raw)
    assert MARK not in raw and PREFIX.encode() not in raw, "private event data disclosed"


def post(address, key, body, expected, *, media="application/json", split=False):
    port, route = address
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=5)) as client:
        def chunks():
            # Break halfway through one UTF-8 character. No response or
            # journal entry is possible until the complete object arrives.
            cut = body.index("🧵".encode()) + 2
            yield body[:cut]
            assert not select.select([client.sock], [], [], 0.06)[0]
            assert hooks.cli("runs") == []
            yield body[cut:]

        client.request("POST", route, chunks() if split else body, {
            "Authorization": "Bearer " + hooks.TOKEN,
            "Idempotency-Key": PREFIX + key,
            "Content-Type": media,
            "Content-Length": str(len(body)),
        })
        with client.getresponse() as reply:
            raw = reply.read()
            public(reply.headers.as_bytes() + raw)
            assert reply.status == expected, (expected, reply.status)
            assert reply.getheader("Content-Type") == "application/json"
            assert reply.getheader("Cache-Control") == "no-store"
            assert int(reply.getheader("Content-Length")) == len(raw)
            data = json.loads(raw)
            if expected == 202:
                assert set(data) == {"run_id"}
                return data["run_id"]
            assert data == {"error": "invalid_request"}


def delivered(owner, run):
    # Wait for the foreground completion record before a second delivery.
    lines = b""
    deadline = monotonic() + 5
    while lines.count(b"\n") < 2:
        assert select.select([owner.stdout], [], [], max(0, deadline - monotonic()))[0]
        block = os.read(owner.stdout.fileno(), 4096)
        assert block, "listener stopped before completing the run"
        lines += block
    public(lines)
    accepted, finished = map(json.loads, lines.splitlines())
    assert accepted["event"] == "accepted" and finished["event"] == "finished"
    assert accepted["run_id"] == finished["run_id"] == run
    assert finished["status"] == "succeeded"
    saved = hooks.cli("show", run)
    binding = hooks.cli("show", run, "--inputs", "received")["inputs"]["in"]
    value = saved["nodes"]["event"]["output"]
    assert binding["value"] == saved["nodes"]["received"]["output"] == value
    assert binding["bytes"] == len(value.encode())
    return value


def check():
    hooks.FILE.write_bytes(SOURCE)
    # Preserve number lexemes, key order, escapes and spaces inside strings.
    compact = r'{"note":"private-fixture 🧵 \u2603  \n","n":[-0,1.2300e+02,18446744073709551621]}'
    body = (" \n" + compact.replace(',"n"', ',\t"n"') + "\r\n").encode()
    limit = b'{"private-fixture":"'.ljust(LIMIT - 2, b"p") + b'"}'
    assert len(limit) == LIMIT
    with hooks.listener() as (owner, address):
        for bad in (b'["private-fixture"]', b'{"private-fixture":[{"a":1,"\\u0061":2}]}'):
            post(address, "one", bad, 400)
        post(address, "one", body, 415, media="text/plain")
        post(address, "one", body, 415, media="application/json; charset=utf-16")
        post(address, "one", limit + b" ", 413)
        assert hooks.cli("runs") == []
        first = post(address, "one", body, 202, media="Application/JSON; Charset=UTF-8", split=True)
        assert delivered(owner, first) == envelope("one", compact)
        second = post(address, "two", limit, 202)
        assert delivered(owner, second) == envelope("two", limit.decode())
        assert first != second
        assert {row["run_id"] for row in hooks.cli("runs")} == {first, second}
        stop(owner)
    assert hooks.FILE.read_bytes() == SOURCE

    graph = json.loads(SOURCE)
    webhook = next(t for t in graph["triggers"] if t["id"] == "inbox")
    del webhook["input"]
    hooks.FILE.write_text(json.dumps(graph))
    with hooks.listener() as (owner, address):
        run = post(address, "three", body, 202)
        assert json.loads(delivered(owner, run)) == graph["nodes"][0]["task"]["value"]
        public(json.dumps(hooks.cli("show", run, "--workflow")).encode())
        public(json.dumps(hooks.cli("runs")).encode())
        stop(owner)


def envelope(key, compact):
    return '{"kind":"webhook","trigger":"inbox","delivery_id":"' + PREFIX + key + '","body":' + compact + "}"


def stop(owner):
    owner.terminate()
    assert owner.wait(timeout=5) == 130
    public(owner.stdout.read() + owner.stderr.read())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    hooks.WEAVE = parser.parse_args().weave.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="weave-webhook-") as tmp, chdir(tmp):
        check()
    print("PASS local HTTP client, split UTF-8, JSON spelling, 64 KiB, samples and privacy")
