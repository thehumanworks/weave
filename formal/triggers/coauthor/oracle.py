"""Interleave complete operator, MCP and listener histories over concrete bytes."""

import json
import sys
from itertools import product

BASE = b'{"kind":"webhook","id":"daily","input":"old"}'
PATCH = BASE.replace(b'"old"', b'"new"')
WRITES = {"format": BASE + b"\n", "undo": BASE, "published": PATCH}
NAMES = {BASE: "base", PATCH: "patch", BASE + b"\n": "space"}

# Each actor lists its possible outcomes in program order. Keep successful
# and failed reads separate until their observed bytes are known.
CLAIMED = [
    ("reviewed", "spent", "conflict", "closed"),
    ("reviewed", "spent", "published", "reply"),
    ("reviewed", "spent", "published", "lost", "closed"),
]
EDITS = CLAIMED + [("stale", "abandon")] + [("stale",) + attempt for attempt in CLAIMED]
DELIVERIES = [
    ("early",),
    ("waiting", "late"),
    ("waiting", "checked", "pending", "started"),
]
SAVES = [(), ("format",), ("undo",), ("format", "undo"), ("undo", "format")]
NEEDS_BASE = {"format", "reviewed", "published", "waiting", "checked"}
NEEDS_CHANGE = {"undo", "stale", "abandon", "conflict", "early", "late"}
ACTIONS = {
    "reviewed": "recheck", "stale": "recheck", "abandon": "retry", "spent": "spend",
    "published": "publish", "conflict": "publish", "closed": "duplicate",
    "early": "offer", "waiting": "offer", "late": "observe",
    "checked": "observe", "pending": "commit", "started": "launch",
}


def interleave(actors, history=(), content=BASE):
    if not any(actors):
        yield history
    for i, items in enumerate(actors):
        if not items:
            continue
        step = items[0]
        if step in (NEEDS_CHANGE if content == BASE else NEEDS_BASE):
            continue
        remaining = actors[:i] + (items[1:],) + actors[i + 1:]
        yield from interleave(remaining, history + (step,), WRITES.get(step, content))


def project(history):
    def last(group, fallback):
        return next((step for step in reversed(history) if step in group), fallback)

    edit = last(EDIT_EVENTS, "approved")
    delivery = last(LISTENER_EVENTS, "open")
    if delivery in ("early", "late"):
        delivery = "stopped"
    current = NAMES[WRITES.get(last(WRITES, None), BASE)]
    snapshot = "base" if "pending" in history else "none"
    started = "base" if "started" in history else "none"
    flags = "".join("+" if step in history else "-" for step in ("format", "undo"))
    return "/".join([edit, delivery, current, snapshot, started]) + flags


EDIT_EVENTS = set().union(*EDITS)
LISTENER_EVENTS = set().union(*DELIVERIES)


def compare(path):
    expected = set()
    for actors in product(EDITS, DELIVERIES, SAVES):
        for history in interleave(actors):
            before = project(())
            for index, step in enumerate(history):
                after = project(history[:index + 1])
                retried = step == "reviewed" and "stale" in history
                expected.add((before, "retry" if retried else ACTIONS.get(step, step), after))
                before = after
    actual = set()
    with open(path, encoding="utf-8") as stream:
        for line in stream:
            line = line.strip()
            if not (line.startswith("<<") and line.endswith(">>")):
                sys.exit(f"Unexpected coauthor trace {line}")
            actual.add(tuple(json.loads("[" + line[2:-2] + "]")))
    if actual != expected:
        missing = sorted(expected - actual)
        extra = sorted(actual - expected)
        sys.exit(f"Coauthor edges differ: {len(missing)} missing {missing[:3]}, "
                 f"{len(extra)} extra {extra[:3]}")
    states = {key for before, _, after in expected for key in (before, after)}
    print(f"Coauthor oracle  {len(states)} states, {len(actual)} labelled transitions agree")


if __name__ == "__main__":
    compare(sys.argv[1])
