"""Enumerate all call histories, deriving grant consumption from delivery states."""

import json
import sys
from typing import NamedTuple


CONSUMED = {"held", "sent", "reply", "lost", "stopped"}
TERMINAL = {"reply", "lost", "stopped"}


class State(NamedTuple):
    op: str
    mismatch: str
    authorized: bool
    current: bool = True
    calls: tuple = ("waiting", "waiting", "dormant")

    @property
    def number(self):
        return 2 if self.calls[2] != "dormant" else int(self.authorized)

    @property
    def spent(self):
        relevant = self.calls[2:] if self.number == 2 else self.calls[:2]
        return not CONSUMED.isdisjoint(relevant)

    def advance(self, i, status):
        calls = (*self.calls[:i], status, *self.calls[i + 1:])
        return self._replace(calls=calls)

    def key(self):
        grant = f"{self.number}{'+' if self.spent else '-'}{'=' if self.current else '!'}"
        return "/".join((self.op, self.mismatch, grant, *self.calls))


def initial():
    for op, extra in [("edit", ["base"]), ("run", []), ("retry", ["revision"])]:
        yield State(op, "exact", False)
        for field in ["exact", "action", "workspace", "target", "snapshot", *extra]:
            yield State(op, field, True)


def outcomes(s):
    if s.current:
        yield "change", s._replace(current=False)
        if s.op == "run" and s.number == 1 and TERMINAL.intersection(s.calls):
            yield "renew", s.advance(2, "waiting")
    for i, status in enumerate(s.calls):
        available = s.number == (1, 1, 2)[i] and not s.spent
        if status in {"waiting", "checked"}:
            yield "stop", s.advance(i, "denied")
            if status == "waiting":
                exact = i != 0 or s.mismatch == "exact"
                admit = available and exact and s.current
                yield "review", s.advance(i, "checked" if admit else "denied")
            else:
                yield "claim", s.advance(i, "held" if available else "denied")
        elif status == "held":
            yield "stop", s.advance(i, "stopped")
            after = s.advance(i, "sent" if s.current else "stopped")
            yield "dispatch", after._replace(current=s.current and s.op == "run")
        elif status == "sent":
            for result in ("reply", "lost"):
                yield result, s.advance(i, result)


def compare(path, starts=initial, transitions=outcomes, label="MCP"):
    pending = list(starts())
    visited = set()
    expected = set()
    while pending:
        state = pending.pop()
        if state in visited:
            continue
        visited.add(state)
        for event, successor in transitions(state):
            expected.add((state.key(), event, successor.key()))
            pending.append(successor)
    actual = set()
    with open(path, encoding="utf-8") as stream:
        for line in stream:
            line = line.strip()
            if not (line.startswith("<<") and line.endswith(">>")):
                sys.exit(f"Unexpected TLC output: {line}")
            actual.add(tuple(json.loads("[" + line[2:-2] + "]")))
    if actual != expected:
        missing = sorted(expected - actual)
        extra = sorted(actual - expected)
        sys.exit(f"{label} transitions differ: {len(missing)} missing {missing[:3]}, "
                 f"{len(extra)} extra {extra[:3]}")
    keys = {s.key() for s in visited}
    print(f"{label} oracle  {len(keys)} states, {len(expected)} non-idle transitions agree")


if __name__ == "__main__":
    compare(sys.argv[1])
