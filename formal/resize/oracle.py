"""Replay every input from every reachable screen and compare labelled edges."""

from collections import deque
from dataclasses import dataclass, replace
from functools import cache
import json
import sys
from pathlib import Path

# Screen before resize, after resize and the cell to repeat.
CASES = {
    "delete": ((22, 20), (22, 14), (7, 12)),
    "fresh": ((22, 20), (22, 10), (9, 8)),
    "draft": ((38, 20), (22, 20), (12, 0)),
    "grow": ((22, 20), (38, 20), (12, 0)),
    "desktop": ((124, 35), (38, 35), (30, 1)),
    "stop": ((38, 20), (22, 20), (12, 0)),
    "remove": ((38, 20), (22, 20), (12, 0)),
}
MENUS = {
    "draft": ("save", "discard"), "grow": ("save", "discard"),
    "desktop": ("save", "discard"), "stop": ("back", "stop"),
    "remove": ("back", "remove"),
}
CHECKED = {"delete", "fresh", "save"}
KEYS = ("a", "y", "s", "d", "enter", "end", "esc", "paste")


@cache
def screen(case, width, height, paused):
    rows = [["-"] * width for _ in range(height)]
    for row in rows[-2:]:
        row[:width // 4] = ["back"] * (width // 4)
    if paused:
        width_of_review = min(24, width - 2)
        start = (width - width_of_review) // 2
        for row in rows[2:4]:
            row[start:start + width_of_review] = ["review"] * width_of_review
    elif case in MENUS:
        left, right = MENUS[case]
        for row in rows[:2]:
            row[:] = [left] * (width // 2) + [right] * (width - width // 2)
    else:
        for row in rows[-2:]:
            for x in range(width // 4, width // 2):
                row[x] = case
    return rows


@dataclass(frozen=True)
class Screen:
    case: str
    size_index: int = 0
    paused: bool = False
    selected: bool = False
    stale: bool = False
    finger: tuple = ((0, 0), "-")
    via: str = "-"
    outcome: str = "-"

    def label(self):
        focus = "last" if self.selected else "back"
        return (self.case, self.size_index, self.paused, not self.paused,
                focus, self.stale, False, self.finger, False, self.via, self.outcome)

    def transitions(self):
        if self.outcome != "-":
            return
        case = self.case
        if self.size_index < 2:
            yield "resize", Screen(case, self.size_index + 1, True, stale=self.stale)
        if not self.stale and case not in ("stop", "remove"):
            yield "change", replace(self, stale=True)
        width, height = CASES[case][self.size_index % 2]
        rows = screen(case, width, height, self.paused)
        buttons = {"old": CASES[case][2], "left": (0, 1), "right": (width - 1, 0),
                   "back": (0, height - 1), "primary": (width // 4, height - 1)}
        if self.paused or self.via == "review":
            buttons["review"] = (width // 2, 2)
        for name, (x, y) in buttons.items():
            # Every Down replaces any previous capture, even on blank cells.
            action = rows[y][x]
            finger = ((x, y), action) if action != "-" else ((0, 0), "-")
            yield "down/" + name, replace(self, finger=finger)

        # Presses are cleared on resize, key input, paste and release.
        base = replace(self, finger=((0, 0), "-"), via="-")
        location, held = self.finger
        x, y = location
        action = held if held == rows[y][x] else "-"
        source = "up"
        if location == CASES[case][2] and action not in ("-", "back", "review"):
            source = "old"
        yield "up", base.choose(action, source)

        shortcuts = {"esc": "back"}
        if self.paused:
            shortcuts["a"] = "review"
        elif case in MENUS:
            first, last = MENUS[case]
            shortcuts.update(end="select", enter=last if self.selected else "back")
            shortcuts["y" if case == "remove" else "d"] = last
            if first == "save":
                shortcuts["s"] = first
        else:
            shortcuts.update(y=case, enter="back")
        for key in KEYS:
            yield key, base.choose(shortcuts.get(key, "-"), key)

    def choose(self, action, source):
        if action == "-":
            return self
        if action == "review":
            return replace(self, paused=False, via="review" if source == "up" else "-")
        if action == "select":
            return replace(self, selected=True)
        result = "refused" if action in CHECKED and self.stale else action
        return replace(self, outcome=result, via=source)


def replay(case, actions):
    current = Screen(case)
    for action in actions.split():
        current = dict(current.transitions())[action]
    return current


def witnesses():
    for name, (_, (w, h), (x, y)) in CASES.items():
        previous = screen(name, w, h, False)
        assert previous[y][x] not in ("-", "back")
        assert replay(name, "resize down/old up").paused
        assert replay(name, "resize down/review resize up").paused
        assert replay(name, "resize down/review up down/review up").outcome == "-"
        assert replay(name, "resize y d s enter").paused
    assert replay("grow", "end resize a enter").outcome == "back"
    assert replay("fresh", "resize a y").outcome == "fresh"
    assert replay("fresh", "resize a down/primary change up").outcome == "refused"
    assert replay("draft", "resize change a s").outcome == "refused"
    assert replay("delete", "resize change a y").outcome == "refused"


def enumerate_graph():
    pending = deque(Screen(case) for case in CASES)
    visited, edges = set(), set()
    while pending:
        before = pending.popleft()
        if before not in visited:
            visited.add(before)
            for event, after in before.transitions():
                edges.add((before.label(), event, after.label()))
                pending.append(after)
    return len(visited), edges


def tuples(value):
    return tuple(map(tuples, value)) if isinstance(value, list) else value


def verify_cells(grids):
    total = 0
    for case, (first, second, _) in CASES.items():
        for width, height in (first, second):
            for paused in (False, True):
                key = (case, width, height, paused)
                actual = grids.pop(key)
                expected = screen(*key)
                assert len(actual) == height and all(len(row) == width for row in actual)
                for y, (left, right) in enumerate(zip(expected, actual)):
                    for x, (want, got) in enumerate(zip(left, right)):
                        total += 1
                        if want != got:
                            raise SystemExit(f"{key} at ({x},{y}) expected {want}, got {got}")
                        if got == "review":
                            assert screen(case, width, height, False)[y][x] == "-"
    assert not grids, grids.keys()
    return total


if __name__ == "__main__":
    witnesses()
    count, expected = enumerate_graph()
    actual, grids = set(), {}
    for line in Path(sys.argv[1]).read_text().splitlines():
        raw = line.replace("<<", "[").replace(">>", "]")
        record = json.loads(raw.replace("TRUE", "true").replace("FALSE", "false"))
        if record[0] == "layout":
            grids[tuple(record[1:5])] = record[5]
        else:
            actual.add(tuples(record))
    if expected != actual:
        raise SystemExit(f"Missing {sorted(expected-actual)[:2]}\nUnexpected {sorted(actual-expected)[:2]}")
    cells = verify_cells(grids)
    print(f"Resize oracle  {count} states, {len(expected)} labelled transitions, {cells} cells agree")
