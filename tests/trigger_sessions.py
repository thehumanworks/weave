"""Exercise exact file selection, final-run supervision and manual recovery.

A foreground listener cannot silently follow an alias or replacement journal.
One active delivery excludes a manual retry of another triggered run, in
either order. An explicit replay keeps its origin and leaves receipts alone.
"""
import argparse
import json
import signal
import subprocess
from pathlib import Path

import trigger_receipts as h


def check_selection(gate):
    alias = Path(h.FILE.name.upper())
    if alias.exists() and alias.samefile(h.FILE):
        # One selected name for one file. A different spelling on APFS
        # used to admit the same delivery twice through distinct listeners.
        assert h.cli("listen", alias, "inbox", *h.OPTIONS, code=2)["error"]
    for name in ("fixture.json/", "fixture.json/.", "../" + Path.cwd().name + "/fixture.json"):
        assert h.cli("listen", name, "inbox", *h.OPTIONS, code=2)["error"]
    with h.listener() as (owner, address):
        with h.worker(gate, "first", h.post(address, "first", 202)) as run:
            pass
        h.finished(run)
        # Same path and same content, new inode, as in an atomic editor save.
        replacement = Path("swap")
        replacement.write_bytes(h.FILE.read_bytes())
        replacement.replace(h.FILE)
        assert h.post(address, "first", 200) == run
        h.DB.parent.rename("backup")
        try:
            assert owner.wait(timeout=2) == 2
            assert json.loads(owner.stdout.readlines()[-1])["reason"] == "changed"
            assert not h.DB.exists()
        finally:
            Path("backup").rename(h.DB.parent)
    with h.listener() as (_, address):
        assert h.post(address, "first", 200) == run
    assert len(h.launches()) == 1


def check_rename():
    # A path can resolve after a case-only rename on a folding filesystem.
    # The old listener must disarm before it can use a second receipt scope.
    alias = Path(h.FILE.name.upper())
    with h.listener() as (owner, _):
        h.FILE.rename(alias)
        assert owner.wait(timeout=3) == 2
        assert json.loads(owner.stdout.readlines()[-1])["reason"] == "changed"
        assert h.launches() == []


def check_stop(gate, cause, limit):
    options = ("--port", "0", "--max-runs", str(limit), "--timeout", "1" if cause == "timeout" else "15")
    with h.listener(options=options) as (owner, address):
        run = h.post(address, "last", 202)
        child, _ = gate.accept()
        with child:
            if cause == "signal":
                owner.send_signal(signal.SIGINT)
            if cause == "output":
                owner.stdout.close()
            assert owner.wait(timeout=4) == {"signal": 130, "output": 2, "timeout": 0}[cause]
            assert b"panicked" not in h.private(owner.stderr.read())
            assert h.cli("show", run)["status"] == "cancelled"
            assert not Path("effect").exists()
            if cause != "output":
                events = [json.loads(line) for line in h.private(owner.stdout.read()).splitlines()]
                assert events[-2]["status"] == "cancelled"
                assert events[-1]["reason"] == ("signal" if cause == "signal" else "limit")
                if cause == "timeout":
                    assert events[-2]["timed_out"] is True


def check_repair(gate):
    # Cancel a settled run so its recovery is legal in isolation.
    with h.listener() as (owner, address):
        first = h.post(address, "earlier", 202)
        child, _ = gate.accept()
        with child:
            owner.terminate()
            assert owner.wait(timeout=4) == 130
    saved = h.cli("show", first)
    assert saved["status"] == "cancelled"
    options = ("--revision", str(saved["revision"]))
    with h.listener() as (_, address):
        with h.worker(gate, "new", h.post(address, "new", 202)) as active:
            for action in [("--from", "work"), ("--all",)]:
                error = h.cli("retry", first, *options, *action, code=2)["error"]
                assert "trigger" in error and "busy" in error and active in error, error
                assert h.cli("show", first)["revision"] == saved["revision"]
            assert len(h.cli("runs")) == len(h.launches()) == 2
        h.finished(active)
        for action in [("--from", "work"), ("--all",)]:
            with subprocess.Popen([h.WEAVE, "retry", first, *action, "--json"], env=h.env(),
                                  stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as repair:
                with h.worker(gate, "earlier") as current:
                    assert (current == first) == ("--from" in action)
                    h.post(address, "different", 429)
                    assert h.post(address, "earlier", 200) == first
                out, err = repair.communicate(timeout=5)
                assert repair.returncode == 0, h.private(err)
                assert json.loads(h.private(out))["run_id"] == current
        replay = h.cli("show", current)
        assert replay["trigger"] == {**saved["trigger"], "replay_of": first}
        assert h.cli("show", current, "--workflow") == h.cli("show", first, "--workflow")
        assert h.post(address, "earlier", 200) == first
        assert len(h.launches()) == 4


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    h.WEAVE = parser.parse_args().weave.resolve(strict=True)
    with h.workspace():
        check_rename()
    with h.workspace() as gate:
        check_selection(gate)
    for cause, limit in [("output", 1), ("output", 3), ("signal", 1), ("timeout", 1)]:
        with h.workspace() as gate:
            check_stop(gate, cause, limit)
    with h.workspace() as gate:
        check_repair(gate)
    print("PASS foreground source identity, final cancellation and serialized event recovery")


if __name__ == "__main__":
    main()
