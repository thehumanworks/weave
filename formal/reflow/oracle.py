"""Enumerate actual two-row footer geometry and compare TLC's input graph."""

from collections import deque
from dataclasses import dataclass, replace
import json
from pathlib import Path
import sys

# Starting width, destination width, contact column, Flow, destination action.
LAYOUTS = ((48, 22, 18, True, "run"),
           (80, 38, 29, True, "save"),
           (124, 48, 46, False, "run"))
POINTS = range(1, 5)


def footer(width, flow, page):
    # Paint a complete row. The lower row has the same hit targets.
    row = []
    if page == "edit":
        buttons = ["cancel", "apply", "clear", "copy"]
    elif flow:
        if width < 30:
            row = ["up"] * (width // 8) + ["down"] * (width // 8)
            buttons = ["add", "menu", "save", "run"]
        else:
            buttons = ["up", "down", "add", "edit", "menu", "save", "run"]
    else:
        buttons = ["add"]
        if width >= 30:
            buttons += ["nodes", "wire"]
        if width >= 68:
            buttons += ["edit"]
        buttons += ["menu", "save", "run"]
    start = len(row)
    for i, name in enumerate(buttons, 1):
        end = start + i * (width - start) // len(buttons)
        row.extend([name] * (end - len(row)))
    return row


def geometry():
    # Count the former Apply cells now covering Run or Save. Check both
    # footer rows and enough space to use one distinct cell, even with two
    # different endpoints blocked. The heights are unchanged in each pair.
    collisions = {"run": 0, "save": 0}
    pairs = 0
    widths = range(22, 181)
    apply = {w: {x for x, key in enumerate(footer(w, False, "edit")) if key == "apply"}
             for w in widths}
    for flow in (True, False):
        for w in widths:
            row = footer(w, flow, "board")
            for op in collisions:
                target = {x for x, key in enumerate(row) if key == op}
                assert 2 * len(target) > 2
                for old, cells in apply.items():
                    if old != w:
                        collisions[op] += 2 * len(cells & target)
            pairs += len(widths) - 1
    # Every point in each 2x2 patch must address the same button. A held
    # press leaves the command pending, so the shifted target there is Copy.
    for old, new, x, flow, op in LAYOUTS:
        for page, width, name in (("edit", old, "apply"), ("edit", new, "copy"),
                                  ("board", new, op),
                                  ("board", old, "add" if flow else "wire")):
            assert footer(width, flow, page)[x:x+2] == [name, name]
    print(f"Reflow geometry  {pairs:,} width changes, {collisions['run']:,} Apply to Run "
          f"and {collisions['save']:,} Apply to Save cells")


@dataclass(frozen=True)
class Screen:
    layout: int
    small: bool = False
    page: str = "edit"
    path: tuple = (1,)
    stale: bool = False
    pressed: bool = True

    def target(self, point):
        old, new, x, flow, _ = LAYOUTS[self.layout - 1]
        width = new if self.small else old
        return footer(width, flow, self.page)[x + (point - 1) % 2]

    def label(self):
        start, end = (self.path + (0, 0))[:2]
        return (self.layout, self.small, self.page, start, end, self.stale,
                self.target(start) if self.pressed else "-")

    def actions(self):
        if self.page not in ("edit", "board"):
            return
        yield "hover", 0, "-", self
        yield "inside", 0, "-", self
        idle = replace(self, pressed=False)
        yield "resize", 0, "-", replace(idle, small=not self.small, stale=bool(self.path))
        for key in ("drag", "wheel"):
            yield key, 0, "-", idle
        fresh = Screen(self.layout, self.small, self.page, (), False, False)
        for key in ("key", "paste"):
            yield key, 0, "-", fresh
        editing = self.page == "edit"
        op = "apply" if editing else LAYOUTS[self.layout - 1][-1]
        yield "shortcut", 0, op, replace(fresh, page="board" if editing else op)
        for point in POINTS:
            if self.stale and point in self.path:
                yield "down", point, "block", idle
            else:
                yield "down", point, "press", replace(fresh, path=(point,), pressed=True)
            if not self.pressed:
                yield "up", point, "-", idle
                continue
            action = self.target(point)
            page = "board" if action == "apply" else action
            yield "up", point, action, replace(idle, page=page, path=self.path + (point,))


def graph():
    queue = deque(Screen(i) for i in range(1, len(LAYOUTS) + 1))
    seen, edges = set(), set()
    while queue:
        source = queue.popleft()
        if source in seen:
            continue
        seen.add(source)
        for kind, point, op, target in source.actions():
            edges.add((source.label(), kind, point, op, target.label()))
            queue.append(target)
        if source.stale:
            assert len(set(POINTS) - set(source.path)) >= 2
    return len(seen), edges


def replay(state, steps):
    for step in steps.split():
        available = {k + (str(p) if p else ""): s for k, p, _, s in state.actions()}
        state = available[step]
    return state


def journeys():
    for i, (*_, op) in enumerate(LAYOUTS, 1):
        waiting = replay(Screen(i), "resize up2 down1 up1")
        assert waiting.page == "edit" and waiting.stale and waiting.path == (1,)
        saved = replay(Screen(i), "up2 resize")
        assert saved.page == "board" and saved.stale and saved.path == (1, 2)
        repeats = "down1 up1 hover wheel resize resize up2 drag down2 up2"
        assert replay(saved, repeats) == saved
        assert replay(saved, "shortcut").page == op
        assert replay(saved, "down3 up3").page == op
        for key in ("key", "paste"):
            assert replay(saved, f"{key} down1 up1").page == op
        assert replay(Screen(i), "resize resize up1").page == "edit"
        assert replay(Screen(i), "drag up1").page == "edit"


def freeze(value):
    return tuple(map(freeze, value)) if isinstance(value, list) else value


if __name__ == "__main__":
    geometry()
    journeys()
    count, expected = graph()
    actual = set()
    for line in Path(sys.argv[1]).read_text().splitlines():
        raw = line.replace("<<", "[").replace(">>", "]")
        actual.add(freeze(json.loads(raw.replace("TRUE", "true").replace("FALSE", "false"))))
    if actual != expected:
        raise SystemExit(f"Missing {sorted(expected - actual)[:2]}\nUnexpected {sorted(actual - expected)[:2]}")
    print(f"Reflow oracle  {count:,} states, {len(actual):,} labelled transitions agree")
