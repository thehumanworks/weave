"""Serialize triggered rollback, hook retry and confirmation against a delivery.

While B holds the source, repairing A must launch no hook and advance no
revision. Once B settles, the identical request may proceed. An incomplete
rollback holds the source even between commands. Manual sample runs are
outside this policy.
"""

import argparse
import json
import subprocess
from pathlib import Path

import trigger_receipts as h
from recovery import WAIT


TRACE = 'echo "$WEAVE_RUN_ID $WEAVE_STEP_ID $WEAVE_PHASE $WEAVE_ATTEMPT" >> hooks; '


def fixture(fail_once):
    graph = json.loads(h.FILE.read_bytes())
    work = graph["nodes"][1]["task"]
    # Only real deliveries pause at the socket. A manual run of the same
    # source can finish independently while a delivered event is pending.
    work["command"] = "if test -f sample; then cat; exit; fi; " + work["command"]
    work["compensate"] = TRACE + WAIT + "cat"
    # The second effect is observable even on the failed first attempt.
    undo = TRACE + 'cat > "undone.$WEAVE_RUN_ID"'
    if fail_once:
        undo += '; test "$WEAVE_ATTEMPT" = 2'
    graph["nodes"].append({"id": "finish", "task": {
        "kind": "shell", "command": "cat", "inputs": {"in": "text"}, "compensate": undo,
    }})
    graph["edges"].append({"from": "work.out", "to": "finish.in"})
    h.FILE.write_text(json.dumps(graph))


def trace():
    return Path("hooks").read_text().splitlines() if Path("hooks").exists() else []


def check(gate, action):
    fixture(action != "start")
    with h.listener() as (_, address), h.listener("audit") as (_, audit):
        first = h.post(address, "first", 202)
        with h.worker(gate, "first", first):
            pass
        h.finished(first)
        if action != "start":
            failed = h.cli("rollback", first, code=1)
            assert failed["status"] == "rollback_failed"
            assert trace() == [f"{first} finish rollback 1"]
            assert Path(f"undone.{first}").read_text() == first
        before = h.cli("show", first)
        args = ("rollback", first) if action != "confirm" else ("resolve", first, "finish", "--undone")
        args += ("--revision", str(before["revision"]))

        second = h.post(audit, "second", 202)
        with h.worker(gate, "second", second, "audit"):
            original = trace()
            error = h.cli(*args, code=2)["error"]
            assert "trigger busy" in error and second in error, error
            assert h.cli("show", first) == before and trace() == original
            assert h.post(address, "first", 200) == first
            if action == "start":
                Path("sample").touch()
                manual = h.cli("run", h.FILE)["run_id"]
                Path("sample").unlink()
                assert h.cli("rollback", manual)["status"] == "rolled_back"
                assert trace() == [f"{manual} finish rollback 1", f"{manual} work rollback 1"]
        h.finished(second)
        if action == "confirm":
            confirmed = h.cli(*args)
            assert confirmed["status"] == "rollback_interrupted"
            assert confirmed["revision"] > before["revision"] and trace() == original
            h.post(address, "third", 429)
            args = ("rollback", first, "--revision", str(confirmed["revision"]))

        # Now reverse the order. A owns a live rollback, so B's listener
        # cannot admit another delivery until the last hook settles.
        with subprocess.Popen([h.WEAVE, *args, "--json"], env={**h.env(), "PAUSE": "1"},
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as owner:
            child, _ = gate.accept()
            with child:
                assert h.cli("show", first)["status"] == "rolling_back"
                h.post(audit, "third", 429)
                child.sendall(b"+")
            out, err = owner.communicate(timeout=5)
            assert owner.returncode == 0, h.private(err)
            done = json.loads(h.private(out))
        assert done["status"] == "rolled_back" and done["revision"] > before["revision"]
        assert h.cli("show", first) == done
        expected = [f"{first} finish rollback 1"]
        if action == "retry":
            expected.append(f"{first} finish rollback 2")
        expected.append(f"{first} work rollback 1")
        assert [line for line in trace() if line.startswith(first)] == expected
        with h.worker(gate, "third", h.post(audit, "third", 202), "audit") as third:
            pass
        h.finished(third)
        assert [run for run, _ in h.launches()] == [first, second, third]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    h.WEAVE = parser.parse_args().weave.resolve(strict=True)
    for action in ("start", "retry", "confirm"):
        with h.workspace() as gate:
            check(gate, action)
        print(f"PASS triggered rollback {action} and competing delivery")


if __name__ == "__main__":
    main()
