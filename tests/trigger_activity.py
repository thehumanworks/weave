"""Show the run preventing delivery, even on a different hook or outside the last ten.

An observer must not infer whether a listener is armed, create a missing
journal, expose event data or turn an abandoned run into an idle source.
"""

import argparse
import json
import os
import signal
import sqlite3
import subprocess
from contextlib import chdir, closing
from pathlib import Path

import trigger_receipts as h
from trigger_rollback import fixture


KEY = "private-activity-key"
OUTPUT = "private-activity-result"


def activity(recent, blocker=None, *, file=h.FILE, cwd=".", plain=False):
    def read(*flags):
        cmd = [h.WEAVE, "triggers", file, "--activity", *flags]
        proc = subprocess.run(cmd, cwd=cwd, env=h.env(), stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=7)
        raw = h.private(proc.stdout + proc.stderr).decode()
        for marker in (KEY, OUTPUT, "private receipt", str(Path.cwd()), "WEAVE_RUN_ID"):
            assert marker not in raw, "trigger activity disclosed a path or private data"
        assert proc.returncode == 0, (proc.returncode, proc.stderr[:180])
        return proc.stdout

    locks = set(h.DB.parent.glob("*.lock"))
    doc = json.loads(read("--json"))
    view = doc.pop("activity")
    assert isinstance(doc["as_of_minute"], int)
    assert doc["triggers"] == h.cli("triggers", file)["triggers"]
    assert view["listener"] == "unknown"
    assert [item["run_id"] for item in view["recent"]] == recent
    assert (view["blocker"] and view["blocker"]["run_id"]) == blocker
    if plain:
        text = read().decode()
        assert "Listener unknown" in text
        if blocker:
            assert "Blocked" in text and blocker in text and view["blocker"]["status"] in text
    assert set(h.DB.parent.glob("*.lock")) == locks

    if recent or blocker:
        # Cross-check response fields against the CLI's full journal projection.
        saved = {row["run_id"]: row for row in h.cli("runs")}
        for item in view["recent"] + ([view["blocker"]] if blocker else []):
            for field in ("revision", "status", "trigger"):
                assert item[field] == saved[item["run_id"]][field], field
    return view


def check_empty():
    fixture(False)
    original = h.FILE.read_bytes()
    activity([], plain=True)
    assert not h.DB.parent.exists()
    h.DB.parent.mkdir(mode=0o700)
    activity([])
    assert not list(h.DB.parent.iterdir())
    Path("sample").touch()
    assert h.cli("run", h.FILE)["status"] == "succeeded"
    activity([])
    # A v1 journal without any trigger history stays that way.
    with closing(sqlite3.connect(h.DB)) as db:
        assert not db.execute("SELECT name FROM sqlite_schema WHERE name LIKE 'trigger_%'").fetchall()
    assert h.FILE.read_bytes() == original


def check_owner_lock(live):
    # Keep the real owner alive on its original inode. A partial restore
    # must never be mistaken for proof that the in-flight effect stopped.
    run = live["run_id"]
    lock = h.DB.parent / f"{run}.lock"
    backup = lock.with_suffix(".bak")

    def signature():
        info = lock.lstat()
        return info.st_dev, info.st_ino, info.st_mode, info.st_nlink, info.st_size, info.st_mtime_ns

    accepted = []
    for kind in ("directory", "fifo", "symlink", "hardlink", "public"):
        lock.rename(backup)
        try:
            if kind == "directory":
                lock.mkdir(mode=0o700)
            elif kind == "fifo":
                os.mkfifo(lock, mode=0o600)
            elif kind == "symlink":
                lock.symlink_to(backup.name)
            elif kind == "hardlink":
                lock.hardlink_to(backup)
            else:
                lock.touch()
                lock.chmod(0o644)
            before = signature()
            proc = subprocess.run([h.WEAVE, "triggers", h.FILE, "--activity", "--json"],
                                  env=h.env(), stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=5)
            raw = h.private(proc.stdout + proc.stderr).decode()
            assert str(Path.cwd()) not in raw and KEY not in raw and "private receipt" not in raw
            assert signature() == before, kind
            if proc.returncode == 0:
                accepted.append(kind)
            else:
                assert proc.returncode == 2 and "error" in json.loads(proc.stdout), kind
        finally:
            if kind == "directory":
                lock.rmdir()
            else:
                lock.unlink(missing_ok=True)
            backup.rename(lock)
        assert h.cli("triggers", h.FILE, "--activity")["activity"]["blocker"] == live
    assert not accepted, f"accepted invalid owner locks: {accepted}"
    assert [row[0] for row in h.launches()] == [run]


def check_loss(gate):
    original = h.FILE.read_bytes()
    copy = Path("another-source.json")
    copy.write_bytes(original)
    Path("elsewhere").mkdir()
    with h.listener() as (owner, inbox), h.listener("audit") as (_, audit):
        # Armed and idle looks the same as stopped. Observation needs no writer.
        with h.hold_writer():
            activity([], plain=True)
        run = h.post(inbox, KEY, 202)
        with h.worker(gate, KEY, run):
            h.post(audit, KEY, 429)
            live = activity([run], run, plain=True)["blocker"]
            assert live["status"] == "running" and live["trigger"]["id"] == "inbox"
            check_owner_lock(live)
            activity([], file=copy)
            activity([], file=h.FILE.resolve(), cwd="elsewhere")
            owner.kill()
            assert owner.wait(timeout=5) == -signal.SIGKILL
            orphan = activity([run], run, plain=True)["blocker"]
            assert orphan["status"] == "interrupted" and orphan["revision"] == live["revision"] + 1
            # The observer must not commit a guess about an external effect.
            with closing(sqlite3.connect(h.DB)) as db:
                assert db.execute("SELECT status, revision FROM runs").fetchall() == [
                    ("running", live["revision"])
                ]
        assert Path("effect").read_text() == run
        h.post(audit, KEY, 429)
        Path("result").write_text(OUTPUT)
        repaired = h.cli("resolve", run, "work", "--revision", str(orphan["revision"]),
                         "--output", "result")
        assert repaired["status"] == "succeeded"
        activity([run], plain=True)
        with h.worker(gate, KEY, h.post(audit, KEY, 202), "audit") as second:
            activity([second, run], second)
        h.finished(second)
        activity([second, run])
        h.cli("forget", run, "--revision", str(repaired["revision"]))
        activity([second])
    with h.listener() as (_, inbox):
        assert h.post(inbox, KEY, 200) == run
    # A duplicate known only through a retained receipt has no history entry.
    activity([second])
    assert [row[0] for row in h.launches()] == [run, second]
    assert h.FILE.read_bytes() == original


def check_bounds(gate):
    fixture(True)
    with h.listener() as (_, inbox), h.listener("audit") as (_, audit):
        first = h.post(inbox, KEY, 202)
        with h.worker(gate, KEY, first):
            pass
        h.finished(first)
        # The replayed shell fixture reads stdin without waiting at the socket.
        Path("sample").touch()
        ids = []
        for _ in range(10):
            replay = h.cli("retry", first, "--all")
            assert replay["trigger"]["replay_of"] == first
            ids.insert(0, replay["run_id"])
        assert "trigger" not in h.cli("run", h.FILE)
        activity(ids)

        # Rollback of a run beyond the recent page can still own this source.
        failed = h.cli("rollback", first, code=1)
        assert failed["status"] == "rollback_failed"
        assert Path(f"undone.{first}").read_text() == first
        activity(ids)
        known = h.cli("resolve", first, "finish", "--undone", "--revision", str(failed["revision"]))
        h.post(audit, "next", 429)
        blocked = activity(ids, first, plain=True)["blocker"]
        assert blocked["status"] == known["status"] == "rollback_interrupted"
        done = h.cli("rollback", first, "--revision", str(blocked["revision"]))
        assert done["status"] == "rolled_back"
        activity(ids)


def check_directory_identity(gate):
    # Same absolute source, cwd and journal after restoring a workspace.
    # The original directory's inode remains alive under a new name.
    Path("project").mkdir()
    original = h.FILE.read_bytes()
    with chdir("project"):
        h.FILE.write_bytes(original)
        Path("gate").symlink_to("../gate")
        with h.listener() as (_, address):
            run = h.post(address, KEY, 202)
            with h.worker(gate, KEY, run):
                pass
            h.finished(run)
        activity([run])
    Path("project").rename("old")
    Path("project").mkdir()
    Path("old/state").rename("project/state")
    with chdir("project"):
        h.FILE.write_bytes(original)
        assert h.cli("show", run)["status"] == "succeeded"
        activity([])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    h.WEAVE = parser.parse_args().weave.resolve(strict=True)
    with h.workspace():
        check_empty()
    print("PASS trigger activity without a journal or prior deliveries")
    with h.workspace() as gate:
        check_loss(gate)
    with h.workspace() as gate:
        check_directory_identity(gate)
    print("PASS private trigger activity, cross-hook blocking, owner loss, repair and scope")
    with h.workspace() as gate:
        check_bounds(gate)
    print("PASS trigger activity with replay and rollback beyond the last ten")
