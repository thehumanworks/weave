"""Optional wall-clock check. Allow two UTC minute boundaries on a quiet host.

Hold the actual state-directory lock across a minute change. A listener that
started a clock before the wait used to publish the wrong first report.
"""
import argparse
import fcntl
import json
import os
from pathlib import Path
import select
import tempfile
import time

import trigger_confirm as confirm
import trigger_start as start


def exercise(cwd):
    start.fixture(cwd)
    source = cwd / start.SOURCE
    graph = json.loads(source.read_bytes())
    graph["triggers"][0]["cron"] = "* * * * *"
    expected = json.dumps(graph).encode()
    source.write_bytes(expected)
    args = ("listen", start.SOURCE, "weekday", "--max-runs", "1")
    plan = start.cli(cwd, *args)
    size = (38, 20)
    with confirm.terminal(cwd, args, size, "weekday") as (child, screen, pipe):
        answer = confirm.review(screen, pipe, child, cwd, plan, size)
        state = cwd.parent / "state"
        state.mkdir(mode=0o700)
        lock = os.open(state, os.O_RDONLY)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX)
            tick = (int(time.time() + 4) // 60 + 1) * 60
            time.sleep(max(0, tick - 2 - time.time()))
            os.write(screen.fileno(), answer + b"\n")
            assert time.time() < tick, "host stalled across test window"
            time.sleep(max(0, tick + 0.3 - time.time()))
            assert not select.select([child.stdout], [], [], 0)[0], "ready before lock"
        finally:
            os.close(lock)

        ready = start.ready_event(child)
        first = time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime(tick + 60))
        assert ready["event"] == "ready" and ready["next_utc"][0] == first
        assert not select.select([child.stdout], [], [], max(0, tick + 58 - time.time()))[0], (
            "unadvertised slot admitted"
        )
        accepted = start.ready_event(child)
        assert accepted["event"] == "accepted"
        assert start.ready_event(child)["event"] == "finished"
        assert start.ready_event(child)["event"] == "stopped"
        confirm.read_terminal(screen)
        assert child.wait(timeout=4) == 0
        runs = start.cli(cwd, "runs")
        assert [r["run_id"] for r in runs] == [accepted["run_id"]]
        assert json.loads((cwd / start.OUTPUT).read_bytes()) == {
            "kind": "schedule", "trigger": "weekday", "scheduled_at": first,
            "unix_minute": tick // 60 + 1,
        }
        assert source.read_bytes() == expected
        print(f"PASS journal lock spans minute, first report at {first}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    start.WEAVE = parser.parse_args().weave.resolve(strict=True)
    start.TOKEN = confirm.hooks.TOKEN
    with tempfile.TemporaryDirectory(prefix="weave-clock-") as folder:
        directory = Path(folder).resolve() / "work"
        directory.mkdir()
        exercise(directory)
