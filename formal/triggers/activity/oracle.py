"""Interleave one Activity read with independent per-run histories in SQLite."""

from collections import defaultdict
from functools import lru_cache
from itertools import product
import json
import sqlite3
import sys


# Complete histories, including disappearance (x) and an absent third run (-).
# Odd revisions are inferred solely from the absence of the corresponding lock.
PROGRAMS = [
    ("f2 x", "f2 r4 s8 x", "f2 r4 r6 s8 x", "f2 r4 i5 i8", "f2 r4 r6 i7 i8",
     "f2 b4 k5 k8", "f2 b4 u8 x"),
    ("s2 x",),
    ("- r2 s4 x", "- r2 i3"),
]
STATUS = dict(f="failed", s="succeeded", u="rolled_back", b="rolling_back",
              r="running", i="interrupted", k="rollback_interrupted")
LOSS = {"running": "interrupted", "rolling_back": "rollback_interrupted"}
LETTERS = {status: tag for tag, status in STATUS.items()}


def writers():
    # Cross products of independent program counters, subject only to exclusion.
    following = defaultdict(set)
    for paths in product(*PROGRAMS):
        scripts = [path.split() for path in paths]
        for offsets in product(*(range(len(path)) for path in scripts)):
            old = tuple(script[i] for script, i in zip(scripts, offsets))
            for j, (script, i) in enumerate(zip(scripts, offsets)):
                if i + 1 < len(script):
                    new = old[:j] + (script[i + 1],) + old[j + 1:]
                    if sum(code[0] in "rbik" for code in new) <= 1:
                        following[old].add(new)
    return following


@lru_cache(None)
def query(db):
    sql = sqlite3.connect(":memory:")
    sql.executescript("""
        CREATE TABLE runs(id TEXT PRIMARY KEY, status TEXT, rev INTEGER,
                          source INTEGER, cwd INTEGER, identity INTEGER);
        CREATE TABLE origins(id TEXT PRIMARY KEY, trigger TEXT, replay INTEGER);
    """)
    locked = set()
    for n, cell in enumerate((*db, "r2", "r2", "r2", "r2"), 1):
        if cell in {"x", "-"}:
            continue
        run = f"{n:016x}"
        name, rev = STATUS[cell[0]], int(cell[1])
        if name in LOSS:
            locked.add(run)
        elif rev % 2:
            name = next(k for k, v in LOSS.items() if name == v)
            rev -= 1
        sql.execute("INSERT INTO runs VALUES(?,?,?,?,?,?)",
                    (run, name, rev, n != 4, n != 5, n != 6))
        if n != 7:
            sql.execute("INSERT INTO origins VALUES(?,?,?)",
                        (run, "daily" if n in (2, 3) else "inbox", n == 2))
    base = """SELECT id,status,rev,trigger,replay FROM runs JOIN origins USING(id)
              WHERE source=1 AND cwd=1 AND identity=1"""
    active = " AND status IN ('running','interrupted','rolling_back','rollback_interrupted')"
    latest = sql.execute(base + " ORDER BY runs.rowid DESC LIMIT 1").fetchone()
    busy = sql.execute(base + active).fetchall()
    assert len(busy) <= 1
    rows = {}
    for raw in sql.execute(base):
        run, name, rev, *rest = raw
        observed = raw
        if name in LOSS and run not in locked:
            observed = (run, LOSS[name], rev + 1, *rest)
        rows[run] = (raw, observed)
    sql.close()
    return latest, next(iter(busy), None), rows, locked


def code(row):
    return row[0][-1] + LETTERS[row[1]] + str(row[2]) if row else "0-"


def graph():
    next_db = writers()
    edges = set()

    @lru_cache(None)
    def visit(db, phase, recent=None, blocker=None, choice="0", result=None, scope="same"):
        key = "/".join(("".join(db), phase, code(recent), code(blocker),
                        "?", choice + code(result), scope))
        if phase in {"refresh", "opened"} or (phase == "view" and recent is None):
            return key
        for new in next_db[db]:
            edges.add((key, "write", visit(new, phase, recent, blocker)))
        latest, occupied, rows, locked = query(db)
        if phase == "request":
            edges.add((key, "scan", visit(db, "scan", latest, occupied)))
        elif phase == "scan":
            outcome = "view"
            if blocker and blocker[1] in LOSS and blocker[0] not in locked:
                raw, observed = rows.get(blocker[0], (None, None))
                if raw != blocker:
                    outcome = "refresh"
                else:
                    if recent == blocker:
                        recent = observed
                    blocker = observed
            edges.add((key, "publish", visit(db, outcome, recent, blocker)))
        else:
            for row in {recent, blocker} - {None}:
                _, fresh = rows.get(row[0], (None, None))
                valid = row == fresh
                after = visit(db, "opened" if valid else "refresh", recent, blocker,
                              row[0][-1], fresh if valid else None)
                edges.add((key, "open", after))
                moved = visit(db, "refresh", recent, blocker, row[0][-1], scope="moved")
                edges.add((key, "open", moved))
        return key

    visit(("f2", "s2", "-"), "request")
    return edges


def compare(path):
    expected = graph()
    actual = set()
    with open(path, encoding="utf-8") as stream:
        for line in stream:
            line = line.strip()
            if not (line.startswith("<<") and line.endswith(">>")):
                sys.exit(f"Unexpected Activity trace {line}")
            actual.add(tuple(json.loads("[" + line[2:-2] + "]")))
    if actual != expected:
        missing, extra = sorted(expected - actual), sorted(actual - expected)
        sys.exit(f"Activity edges differ by {len(missing)} missing {missing[:3]} "
                 f"and {len(extra)} extra {extra[:3]}")
    states = {key for before, _, after in expected for key in (before, after)}
    print(f"Activity oracle  {len(states)} states, {len(expected)} labelled transitions agree")


if __name__ == "__main__":
    compare(sys.argv[1])
