"""Explore the key map as pages and compare every labelled edge with TLC."""

from collections import deque
from dataclasses import dataclass, replace
import json
from pathlib import Path
import sys


@dataclass(frozen=True)
class Screen:
    dirty: bool = False
    page: str = "canvas"
    shown: bool = True
    starts: int = 0
    worker: str = ""
    result: str = ""
    access: str = "ready"
    field: str = ""
    caret: int = 0
    blocked: bool = False

    def label(self):
        unseen = bool(self.result) and self.access == "wait"
        return (self.page, self.shown, self.worker or self.result or "idle",
                unseen, self.starts, self.access == "ready", self.dirty,
                tuple(self.field), self.caret, self.blocked)

    def transitions(self):
        if self.page == "quit" or self.starts == 2:
            return {}
        keys = dict.fromkeys(("r", "back", "q", "ctrl"), ("-", self))
        keys["hide"] = ("resize", replace(self, shown=False))
        keys["show"] = ("resize", replace(self, shown=True))
        if self.worker:
            keys["ctrl"] = ("stop", replace(self, worker="stopping"))
            outcome = "finished" if self.worker == "running" else "cancelled"
            gate = "inside" if self.page == "inspect" else "wait"
            keys["join"] = ("join", replace(self, worker="", result=outcome, access=gate))
        if self.page == "canvas" and not self.worker and not self.dirty:
            keys["q"] = ("quit", replace(self, page="quit"))
        if not self.shown:
            return keys
        if self.page == "canvas":
            if self.worker or self.dirty:
                keys["q"] = ("ask", replace(self, page="ask"))
            viewing = "inside" if self.result and self.access == "wait" else self.access
            keys["inspect"] = ("inspect", replace(self, page="inspect", access=viewing))
            if self.access == "ready":
                keys["r"] = ("launch", Screen(self.dirty, worker="running",
                                              access="wait", starts=self.starts + 1))
            else:
                keys["r"] = keys["inspect"]
            keys["move"] = ("move", replace(self, dirty=True))
            keys["save"] = ("save", replace(self, dirty=False))
            keys["edit"] = ("edit", replace(self, page="edit", field="LR", caret=1))
        elif self.page == "edit":
            keys["back"] = ("back", replace(self, page="canvas", field="", caret=0,
                                            blocked=False))
            if self.worker:
                keys["apply"] = ("reject", replace(self, blocked=True))
            else:
                keys["apply"] = ("commit", Screen(dirty=True, starts=self.starts))
            for key in "rq":
                changed = self
                if self.field == "LR":
                    i = self.caret
                    field = self.field[:i] + key + self.field[i:]
                    changed = replace(self, field=field, caret=i + 1)
                keys[key] = ("type", changed)
        elif self.page == "inspect":
            gate = "wait" if self.worker else "ready"
            keys["back"] = keys["q"] = ("back", replace(self, page="canvas", access=gate))
        else:
            assert self.page == "ask"
            keys["back"] = ("back", replace(self, page="canvas"))
        return keys


def replay(keys, *, dirty=False):
    state = Screen(dirty)
    for key in keys.split():
        _, state = state.transitions()[key]
    return state


def witnesses():
    for sequence in ("r r r join", "r join r r", "r hide r join show r r",
                     "r inspect back join move save r", "r r ctrl join r"):
        seen = replay(sequence)
        assert seen.starts == 1 and seen.page == "inspect" and seen.access == "inside"
    assert replay("r inspect back join").access == "wait"
    for sequence in ("r join r back r", "r r join q r", "r join edit apply r"):
        assert replay(sequence).starts == 2
    for dirty in (True, False):
        for delay in ("ctrl hide q join ctrl show", "hide ctrl ctrl join q show ctrl",
                      "join ctrl hide q ctrl show", "ctrl join ctrl ctrl"):
            keys = "r edit r apply " + delay
            kept = replay(keys, dirty=dirty)
            assert kept.field == "LrR" and kept.caret == 2 and kept.blocked
            assert kept.page == "edit" and kept.dirty == dirty
            applied = replay(keys + " apply", dirty=dirty)
            assert applied == Screen(dirty=True, starts=1)
    assert replay("r ctrl q join").page == "ask"
    assert replay("r ctrl q join back").result == "cancelled"
    assert replay("edit hide q show back hide q").page == "quit"
    assert replay("edit apply hide q").page == "canvas"


def explore():
    queue = deque([Screen(), Screen(dirty=True)])
    visited, edges = set(), set()
    while queue:
        source = queue.popleft()
        if source in visited:
            continue
        visited.add(source)
        for key, (operation, target) in source.transitions().items():
            edges.add((source.label(), key, operation, target.label()))
            queue.append(target)
    return len(visited), edges


def tuples(data):
    return tuple(map(tuples, data)) if isinstance(data, list) else data


if __name__ == "__main__":
    witnesses()
    count, expected = explore()
    actual = set()
    for line in Path(sys.argv[1]).read_text().splitlines():
        raw = line.replace("<<", "[").replace(">>", "]")
        actual.add(tuples(json.loads(raw.replace("TRUE", "true").replace("FALSE", "false"))))
    if actual != expected:
        raise SystemExit(f"Missing {sorted(expected-actual)[:2]}\nUnexpected {sorted(actual-expected)[:2]}")
    print(f"Keys oracle  {count} states, {len(expected)} labelled transitions agree")
