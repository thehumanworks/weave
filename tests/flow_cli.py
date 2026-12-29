"""Exercise saved control flow. Only the loopback-only build gets model work."""

import argparse
import json
import mmap
import os
import shlex
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import closing, contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

KEY = "weave-test-key"
NO_KEY = 'test -z "${OPENAI_API_KEY+x}" || exit 88; '
FILE = Path("flow.json")
RUN = ("run", FILE, "-j4")


def workflow(nodes, edges):
    FILE.write_text(json.dumps({
        "version": 1,
        "nodes": nodes,
        "edges": [{"from": src, "to": dst} for src, dst in edges],
    }))


def node(name, kind, **task):
    return {"id": name, "task": {"kind": kind, **task}}


def shell(name, command, **task):
    return node(name, "shell", command=NO_KEY + command, **task)


def report(process, code=0):
    stdout, stderr = process.communicate(timeout=15)
    assert KEY.encode() not in stdout + stderr, "credential in CLI output"
    assert process.returncode == code, (process.args, process.returncode, stdout[:1000], stderr[:500])
    return json.loads(stdout)


@contextmanager
def launch(*args):
    process = subprocess.Popen(
        [EXE, *args, "--json"], env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    try:
        yield process
    finally:
        process.kill()
        process.communicate(timeout=5)


def cli(*args, code=0):
    with launch(*args) as process:
        return report(process, code)


def crash(owner, step):
    (summary,) = cli("runs")
    run = summary["run_id"]
    live = cli("show", run)
    assert live["nodes"][step]["status"] == "running"
    owner.kill()
    assert owner.wait(timeout=5) == -signal.SIGKILL
    saved = cli("show", run)
    assert saved["status"] == "interrupted" and saved["nodes"][step]["status"] == "unknown"
    cli("resolve", run, step, "--revision", str(live["revision"]), "--failed", code=2)
    for command in ("retry", "resume", "rollback"):
        cli(command, run, code=2)
    assert cli("show", run) == saved
    return run, str(saved["revision"])


# Hold a real child until another result is durable. The socket also lets the
# parent wait for an orphan to finish before resolving its effect.
BARRIER = """
import os, socket, sys
with socket.socket(socket.AF_UNIX) as sock:
    sock.settimeout(30)
    sock.connect(os.getenv("GATE", "gate"))
    sys.exit(0 if sock.recv(1) == b"+" else 1)
"""
WAIT = f"{shlex.quote(sys.executable)} -IBc {shlex.quote(BARRIER)} || exit 1; "


@contextmanager
def gate_socket(name):
    with socket.socket(socket.AF_UNIX) as gate:
        gate.bind(name)
        gate.listen()
        gate.settimeout(10)
        yield gate


@contextmanager
def held():
    with gate_socket("gate") as gate, launch(*RUN) as owner:
        child, _ = gate.accept()
        with child:
            child.settimeout(10)
            yield owner, child


def wait_for(first, status):
    (summary,) = cli("runs")
    deadline = time.monotonic() + 10
    while True:
        nodes = cli("show", summary["run_id"])["nodes"]
        if nodes[first]["status"] == status:
            return nodes
        assert time.monotonic() < deadline, nodes
        time.sleep(0.01)


def exclusion(late):
    # An unrelated delivery fails. The consumer of the false arm must still
    # skip, even when that failure arrives before the guard finishes.
    workflow([
        shell("source", (WAIT if late == "source" else "") + "printf true", output="json"),
        shell("extra", (WAIT if late == "extra" else "") + "exit 1"),
        node("pick", "decision", mode="if"),
        shell("excluded", "touch unwanted", inputs={"a": "json", "b": "text"}),
        node("bundle", "join", inputs={"active": "json", "other": "text"}),
    ], [
        ("source.out", "pick.in"), ("pick.false", "excluded.a"), ("extra.out", "excluded.b"),
        ("pick.true", "bundle.active"), ("excluded.out", "bundle.other"),
    ])
    first, status = ("extra", "failed") if late == "source" else ("pick", "succeeded")
    with held() as (owner, child):
        nodes = wait_for(first, status)
        assert nodes[late]["status"] == "running"
        assert nodes["excluded"]["status"] in ("pending", "skipped")
        child.sendall(b"+")
        done = report(owner, code=1)
    assert done["nodes"]["excluded"]["status"] == "skipped"
    assert not Path("unwanted").exists()
    assert json.loads(done["nodes"]["bundle"]["output"]) == {"active": True}


UNDO = NO_KEY + r"""printf '%s ' "$WEAVE_STEP_ID" >> undo; cat >> undo; echo >> undo"""


def loop(rounds=4, budget=3, interrupt=False):
    # The generator receives the previous decision's entire object and the
    # invariant rules. Record stdin before failing or waiting for a crash.
    pause = 'if test "$i" = 2 && test "$WEAVE_ATTEMPT" = 1; then ' + WAIT + 'fi'
    generate = r"""
set -eu
i=${WEAVE_STEP_ID##*@}
cat > "$WEAVE_RUN_ID.in.$i.$WEAVE_ATTEMPT"
if test -f fail; then rm fail; exit 1; fi
""" + (pause if interrupt else "") + r"""
n=0
if test -f "$WEAVE_RUN_ID.n"; then read -r n < "$WEAVE_RUN_ID.n"; fi
n=$((n+1))
echo "$n" > "$WEAVE_RUN_ID.n"
approved=false
if test "$n" -ge 3; then approved=true; fi
printf '{"run":"%s","draft":%s,"approved":%s}' "$WEAVE_RUN_ID" "$n" "$approved"
"""
    workflow([
        node("seed", "json_input", value={"draft": 0}),
        node("context", "text_input", value="check\nunits"),
        node("cycle", "loop", format="json", max_iterations=rounds),
        dict(shell("generate", generate, inputs={"draft": "json", "rules": "text"},
                   output="json", compensate=UNDO), max_steps=budget),
        shell("left", "cat", inputs={"in": "json"}, output="json", compensate=UNDO),
        shell("right", "printf 'reviewed '; cat", inputs={"in": "json"}),
        node("join", "join", inputs={"left": "json", "right": "text"}),
        node("decide", "decision", mode="if", pointer="/left/approved"),
        shell("publish", 'tee "$WEAVE_RUN_ID.published"', inputs={"in": "json"}, output="json"),
    ], [
        ("seed.out", "cycle.seed"), ("cycle.out", "generate.draft"),
        ("context.out", "generate.rules"), ("generate.out", "left.in"),
        ("generate.out", "right.in"), ("left.out", "join.left"),
        ("right.out", "join.right"), ("join.out", "decide.in"),
        ("decide.false", "cycle.again"), ("decide.true", "publish.in"),
    ])


def check_rounds(saved, repaired=None):
    run, nodes = saved["run_id"], saved["nodes"]
    previous = {"draft": 0}
    for i in (1, 2, 3):
        attempt = 2 if repaired == i else 1
        assert json.loads(nodes[f"cycle/@{i}"]["output"]) == previous
        assert nodes[f"generate/@{i}"]["attempt"] == attempt
        for a in range(1, attempt + 1):
            stdin = Path(f"{run}.in.{i}.{a}").read_text()
            assert json.loads(stdin) == {"draft": previous, "rules": "check\nunits"}
        raw = nodes[f"generate/@{i}"]["output"]
        payload = {"run": run, "draft": i, "approved": i == 3}
        assert json.loads(raw) == payload and nodes[f"left/@{i}"]["output"] == raw
        previous = {"left": payload, "right": "reviewed " + raw}
        joined = nodes[f"join/@{i}"]["output"]
        assert json.loads(joined) == previous
        choice = nodes[f"decide/@{i}"]
        assert choice["output"] == joined
        assert choice["decision"]["selected"] == ["true" if i == 3 else "false"]
    for name in ("cycle", "generate", "left", "right", "join", "decide"):
        assert nodes[f"{name}/@4"]["status"] == "skipped"
        assert nodes[f"{name}/@4"]["attempt"] == 0
    assert "decide/@3.false" in nodes["cycle/@4"]["reason"]
    assert nodes["publish"]["output"] == Path(f"{run}.published").read_text() == joined


def repeat_and_undo():
    loop()
    original = cli(*RUN)
    check_rounds(original)
    run = original["run_id"]
    fresh = cli("retry", run, "--all")
    assert fresh["run_id"] != run and cli("show", run) == original
    check_rounds(fresh)
    expected = [f"{name}/@{i}" for i in (3, 2, 1) for name in ("left", "generate")]
    assert cli("rollback", run, "--dry-run")["execute"] == expected
    assert cli("rollback", run)["status"] == "rolled_back"
    assert Path("undo").read_text().splitlines() == [
        step + " " + original["nodes"][step]["output"] for step in expected
    ]
    assert cli("show", fresh["run_id"]) == fresh


def round_barrier(credits, release):
    # Slow is eligible even though the other port of its consumer is
    # inactive. Keep its predecessor in flight while a Join finishes.
    delay = 'if test "$WEAVE_STEP_ID" = delay/@1; then ' + WAIT + 'fi; cat'
    review = r"""cat >/dev/null
if test "$WEAVE_STEP_ID" = review/@1; then printf '{"ok":true,"repeat":true}'
else printf '{"ok":true,"repeat":false}'; fi"""
    workflow([
        node("seed", "json_input", value={"ok": True}),
        node("head", "loop", format="json", max_iterations=2),
        shell("delay", delay, inputs={"in": "json"}, output="json"),
        dict(shell("slow", 'echo "$WEAVE_STEP_ID" >> starts; cat',
                   inputs={"in": "json"}), max_steps=credits),
        node("gate", "decision", mode="if", pointer="/ok"),
        shell("unused", "exit 9", inputs={"slow": "text", "arm": "json"}),
        node("join", "join", inputs={"active": "json", "unused": "text"}),
        shell("review", review, inputs={"in": "json"}, output="json"),
        node("close", "decision", mode="if", pointer="/repeat"),
        shell("publish", "tee published", inputs={"in": "json"}),
    ], [
        ("seed.out", "head.seed"), ("head.out", "delay.in"),
        ("delay.out", "slow.in"), ("head.out", "gate.in"),
        ("gate.false", "unused.arm"), ("slow.out", "unused.slow"),
        ("gate.true", "join.active"), ("unused.out", "join.unused"),
        ("join.out", "review.in"), ("review.out", "close.in"),
        ("close.true", "head.again"), ("close.false", "publish.in"),
    ])
    success = credits == 2 and release
    with held() as (owner, child):
        nodes = wait_for("review/@1", "succeeded")
        assert nodes["unused/@1"]["status"] == "skipped"
        assert nodes["delay/@1"]["status"] == "running"
        assert nodes["close/@1"]["status"] == "pending"
        assert nodes["head/@2"]["attempt"] == 0
        child.sendall(b"+" if release else b"-")
        saved = report(owner, code=0 if success else 1)
    assert Path("published").exists() == success
    if not release:
        assert saved["nodes"]["close/@1"]["status"] == "blocked"
        assert not Path("starts").exists()
        return
    expected = ["slow/@1", "slow/@2"][:credits]
    assert Path("starts").read_text().splitlines() == expected
    if credits == 1:
        assert saved["nodes"]["slow/@2"]["status"] == "limited"
        assert saved["nodes"]["close/@2"]["status"] == "blocked"


def older_condition():
    # A development build checked literal If fields only at execution.
    # Save a real failed run with dynamic JSON, then replace the producer in
    # its isolated snapshot with the same literal bytes to emulate that build.
    workflow([
        shell("src", """printf '{"x":1}'""", output="json"),
        node("check", "decision", mode="if", pointer="/missing"),
        shell("side", "echo x >> side; printf ok", compensate="echo done >> undo"),
    ], [("src.out", "check.in")])
    original = cli(*RUN, code=1)
    run = original["run_id"]
    graph = json.loads(FILE.read_bytes())
    graph["nodes"][0] = node("src", "json_input", value={"x": 1})
    FILE.write_text(json.dumps(graph))
    with closing(sqlite3.connect(Path(ENV["WEAVE_STATE_DIR"]) / "weave.sqlite3")) as db:
        db.execute("UPDATE runs SET snapshot=? WHERE run_id=?", (FILE.read_bytes(), run))
        db.commit()
    assert cli("show", run)["nodes"] == original["nodes"]
    assert cli("show", run, "--workflow") == graph
    for action in (RUN, ("retry", run, "--all"), ("retry", run), ("resume", run)):
        assert "If pointer" in cli(*action, code=2)["error"]
    assert cli("rollback", run, "--dry-run")["execute"] == ["side"]
    assert cli("rollback", run)["status"] == "rolled_back"
    assert Path("side").read_text() == "x\n" and Path("undo").read_text() == "done\n"


def iteration_limit():
    loop(rounds=2)
    saved = cli(*RUN, code=1)
    run = saved["run_id"]
    final = saved["nodes"]["decide/@2"]
    assert final["status"] == "limited" and final["decision"]["selected"] == ["false"]
    assert saved["nodes"]["publish"]["status"] == "blocked"
    assert not Path(f"{run}.published").exists()
    guidance = subprocess.run([EXE, "show", run], env=ENV, timeout=10,
                              capture_output=True, check=True).stderr
    assert b"Preview with weave retry" not in guidance and b"limit" in guidance
    assert "max_iterations" in cli("retry", run, code=2)["error"]
    assert cli("show", run) == saved


def attempt_limit():
    loop()
    Path("fail").touch()
    failed = cli(*RUN, code=1)
    run = failed["run_id"]
    assert failed["nodes"]["generate/@1"]["status"] == "failed"
    assert failed["outputs"]["generate"] == "generate/@1"
    assert failed["outputs"]["left"] == "left/@1"
    saved = cli("retry", run, "--from", "generate/@1", code=1)
    nodes = saved["nodes"]
    assert nodes["generate/@1"]["attempt"] == 2 and nodes["generate/@2"]["attempt"] == 1
    check_limit(saved)
    check_rounds(cli("retry", run, "--all"))


def check_limit(saved):
    run = saved["run_id"]
    refused = saved["nodes"]["generate/@3"]
    assert saved["outputs"]["generate"] == "generate/@3"
    assert saved["outputs"]["join"] == "join/@2"
    assert refused["status"] == "limited" and refused["attempt"] == 0
    assert not Path(f"{run}.in.3.1").exists() and not Path(f"{run}.published").exists()
    cli("retry", run, code=2)


def interrupted_round(budget):
    loop(budget=budget, interrupt=True)
    with held() as (owner, child):
        run, revision = crash(owner, "generate/@2")
        child.sendall(b"-")
        assert child.recv(1) == b""
    before = cli("show", run)["nodes"]
    cli("resolve", run, "generate/@2", "--revision", revision, "--failed")
    result = cli("retry", run, "--from", "generate/@2", code=1 if budget == 3 else 0)
    for name, record in before.items():
        if record["status"] == "succeeded":
            assert result["nodes"][name] == record
    if budget == 3:
        check_limit(result)
    else:
        check_rounds(result, repaired=2)


ARMS = ["tax", "legal", "audit", "manual"]
MESSAGE = "Review ticket 42\nCheck the amounts.\n"
MODEL = "gpt-6-luna"
SCORES = [0.7, 0.95, 0.7, 0.5]


def reviewers(hold=None, **options):
    arms = [dict(id=name, name=name.title(), threshold=0.5,
                 description=f"The ticket requires {name} review.") for name in ARMS]

    def reviewer(name):
        pause = 'if test "$WEAVE_ATTEMPT" = 1; then ' + WAIT + 'fi; ' if hold == name else ""
        command = ('cat >> "$WEAVE_STEP_ID.in"; ' + pause
                   + 'test ! -f "fail-$WEAVE_STEP_ID" && printf "reviewed by %s" "$WEAVE_STEP_ID"')
        return shell(name, command, inputs={"in": "text"})

    workflow([
        node("ticket", "text_input", value=MESSAGE),
        node("route", "decision", mode="model", arms=arms, timeout_ms=15000, **options),
        *map(reviewer, ARMS),
        node("bundle", "join", inputs=dict.fromkeys(ARMS, "text")),
        shell("publish", "tee published", inputs={"in": "json"}, output="json"),
    ], [
        ("ticket.out", "route.in"),
        *((f"route.{name}", f"{name}.in") for name in ARMS),
        *((f"{name}.out", f"bundle.{name}") for name in ARMS),
        ("bundle.out", "publish.in"),
    ])


def answer(scores):
    return {"model": MODEL, "answers": [
        dict(name=name, type="predicate", probability=score)
        for name, score in zip(ARMS, scores)
    ]}


@contextmanager
def replay(body, status=200):
    """Count every HTTP request. With no response, wait for owner loss."""
    received = threading.Event()
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            self.connection.settimeout(20)
            data = self.rfile.read(int(self.headers["Content-Length"]))
            requests.append((self.path, self.headers.get("Authorization") == "Bearer " + KEY, data))
            received.set()
            if body is None:
                self.rfile.read(1)
                return
            payload = json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        ENV["WEAVE_TEST_DECISIONS_PORT"] = str(server.server_port)
        thread = threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True)
        thread.start()
        try:
            yield received
        finally:
            server.shutdown()
            thread.join(timeout=5)
            del ENV["WEAVE_TEST_DECISIONS_PORT"]
    (request,) = requests
    path, authorized, data = request
    assert path == "/v1/decisions" and authorized and KEY.encode() not in data
    post = json.loads(data)
    assert post["model"] == MODEL and post["input"] == MESSAGE
    assert [q["name"] for q in post["questions"]] == ARMS
    for question in post["questions"]:
        assert question["type"] == "predicate"
        assert f"requires {question['name']} review" in question["instructions"]


def routed(saved, scores, expected):
    nodes = saved["nodes"]
    route = nodes["route"]
    assert route["output"] == MESSAGE and route["attempt"] == 1
    trace = route["decision"]
    assert trace["model"] == MODEL and trace["scores"] == dict(zip(ARMS, scores))
    assert trace["selected"] == expected and all(trace["reasons"][name] for name in ARMS)
    for name in ARMS:
        path = Path(f"{name}.in")
        if name in expected:
            assert path.read_text() == MESSAGE * nodes[name]["attempt"]
        else:
            assert nodes[name]["status"] == "skipped" and not path.exists()
            assert "route." + name in nodes[name]["reason"]
            assert trace["reasons"][name] in nodes[name]["reason"]
    if expected:
        text = Path("published").read_text()
        assert nodes["bundle"]["output"] == text
        assert json.loads(text) == {name: f"reviewed by {name}" for name in expected}
    else:
        assert nodes["bundle"]["status"] == nodes["publish"]["status"] == "skipped"
        assert not Path("published").exists()
    assert cli("show", saved["run_id"]) == saved


def selection(scores, options, expected):
    reviewers(**options)
    with replay(answer(scores)):
        saved = cli(*RUN)
        routed(saved, scores, expected)
        if options.get("fallback") in expected:
            assert saved["nodes"]["route"]["decision"]["reasons"][expected[0]] == "fallback"


def refusal(http):
    reviewers(fallback="manual")
    response = answer(SCORES)
    response["answers"][2] = {"type": "refusal", "name": "audit", "reason": KEY}
    with replay(response if http == 200 else {"error": KEY}, http):
        saved = cli(*RUN, code=1)
        nodes = saved["nodes"]
        assert nodes["route"]["status"] == "failed" and not nodes["route"].get("decision")
        assert all(nodes[name]["status"] == "blocked" for name in ARMS)
        assert not list(Path().glob("*.in")) and not Path("published").exists()
        assert cli("show", saved["run_id"]) == saved


def partial_join(late, first):
    reviewers(hold=late, top_k=2)
    with replay(answer(SCORES)), held() as (owner, child):
        nodes = wait_for(first, "succeeded")
        assert nodes[late]["status"] == "running" and nodes["bundle"]["status"] == "pending"
        assert not Path("published").exists()
        child.sendall(b"+")
        routed(report(owner), SCORES, ["tax", "legal"])


def selective_retry():
    reviewers(top_k=2)
    broken = Path("fail-legal")
    broken.touch()
    with replay(answer(SCORES)):
        failed = cli(*RUN, code=1)
        run, nodes = failed["run_id"], failed["nodes"]
        assert nodes["tax"]["status"] == "succeeded" and nodes["legal"]["status"] == "failed"
        assert nodes["bundle"]["status"] == "blocked" and not Path("published").exists()
        broken.unlink()
        FILE.unlink()  # Recovery must read the saved graph and committed decision.
        retry = ("retry", run, "--from", "legal")
        assert cli(*retry, "--dry-run")["execute"] == ["legal", "bundle", "publish"]
        done = cli(*retry)
        assert done["nodes"]["legal"]["attempt"] == 2
        for step in ("tax", "route"):
            assert done["nodes"][step] == nodes[step]
        routed(done, SCORES, ["tax", "legal"])


def interrupted_decision():
    reviewers(top_k=1)
    with replay(None) as received:
        with launch(*RUN) as owner:
            assert received.wait(10), "no Decisions request"
            run, revision = crash(owner, "route")
        evidence = Path("evidence.json")
        resolve = ("resolve", run, "route", "--revision", revision, "--output", evidence)
        evidence.write_text(json.dumps(answer(SCORES[:-1])))
        cli(*resolve, code=2)
        evidence.write_text(json.dumps(answer(SCORES)))
        saved = cli(*resolve)
        assert saved["nodes"]["route"]["decision"]["selected"] == ["legal"]
        assert not list(Path().glob("*.in"))
        done = cli("resume", run)
        assert done["nodes"]["route"] == saved["nodes"]["route"]
        routed(done, SCORES, ["legal"])


def interrupted_reviewer():
    reviewers(hold="legal", top_k=1)
    with replay(answer(SCORES)):
        with held() as (owner, child):
            run, revision = crash(owner, "legal")
            child.sendall(b"-")
            assert child.recv(1) == b""
        committed = cli("show", run)["nodes"]["route"]
        cli("resolve", run, "legal", "--revision", revision, "--failed")
        done = cli("retry", run, "--from", "legal")
        assert done["nodes"]["route"] == committed
        assert done["nodes"]["legal"]["attempt"] == 2
        routed(done, SCORES, ["legal"])


def transport_guard():
    reviewers()
    failed = cli(*RUN, code=1)
    assert "WEAVE_TEST_DECISIONS_PORT" in failed["nodes"]["route"]["error"]


def cases(exe, tests):
    global EXE, ENV
    EXE = exe
    root = Path.cwd()
    for test, *args in tests:
        with tempfile.TemporaryDirectory() as tmp:
            try:
                os.chdir(tmp)
                ENV = dict(HOME=tmp, PATH=os.environ["PATH"], OPENAI_API_KEY=KEY,
                           WEAVE_STATE_DIR=str(Path.cwd() / "state"))
                test(*args)
                for path in Path("state").rglob("*"):
                    if path.is_file():
                        assert KEY.encode() not in path.read_bytes(), f"credential in {path}"
                print("PASS flow", test.__name__, *args)
            finally:
                os.chdir(root)


def checked_transport(path):
    # A production executable ignores the fixture port. Reject a mistaken
    # binary before invoking any model task, including the missing-port test.
    with (
        path.open("rb") as binary,
        mmap.mmap(binary.fileno(), 0, access=mmap.ACCESS_READ) as data,
    ):
        if data.find(b"test build needs WEAVE_TEST_DECISIONS_PORT") < 0:
            sys.exit("--transport must be compiled with --features test-transport")
    return path.resolve(strict=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--weave", required=True, type=Path)
    parser.add_argument("--transport", type=Path, help="Weave built with --features test-transport")
    args = parser.parse_args()
    if not __debug__:
        sys.exit("Python assertions must be enabled")
    cases(args.weave.resolve(strict=True), [
        (exclusion, "source"), (exclusion, "extra"),
        (repeat_and_undo,), (iteration_limit,), (attempt_limit,), (older_condition,),
        (round_barrier, 1, True), (round_barrier, 2, True), (round_barrier, 2, False),
        (interrupted_round, 3), (interrupted_round, 4),
    ])
    if args.transport:
        cases(checked_transport(args.transport), [
            (transport_guard,),
            (selection, [0.1] * 4, {}, []),
            (selection, [0.1] * 4, {"fallback": "manual"}, ["manual"]),
            (selection, SCORES, {"top_k": 1}, ["legal"]),
            (partial_join, "tax", "legal"), (partial_join, "legal", "tax"),
            (selection, SCORES, {}, ARMS),
            (refusal, 200), (refusal, 503),
            (selective_retry,), (interrupted_decision,), (interrupted_reviewer,),
        ])
