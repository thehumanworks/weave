"""Paint full terminal targets, replay the input histories, compare every edge."""

import json
import sys
from pathlib import Path


QUESTIONS = {
    "quit": ("saveQuit", "discardQuit"),
    "open": ("saveOpen", "discardOpen"),
    "stopQuit": ("-", "endQuit"),
    "deleteKey": ("-", "removeKey"),
}
DECISIONS = {label for pair in QUESTIONS.values() for label in pair} - {"-"}
VISIBLE = DECISIONS | {"run", "save", "grant", "revoke", "stop", "view", "saveKey"}


def toolbar(width, *labels, ends=()):
    """Each button owns both rows, including the spacer after its label."""
    if not ends:
        ends = [(i + 1) * width // len(labels) for i in range(len(labels))]
    cells = ["-"] * width
    left = 0
    for label, right in zip(labels, ends, strict=True):
        assert left < right <= width
        cells[left:right] = [label] * (right - left)
        left = right
    return (cells, cells.copy())


def canvas(width, flow):
    if flow and width < 30:
        arrow = width // 8
        rest = width - arrow * 2
        ends = [arrow] + [arrow * 2 + i * rest // 4 for i in range(5)]
        return toolbar(width, "up", "down", "add", "menu", "save", "run", ends=ends)
    if width < 30:
        return toolbar(width, "add", "menu", "save", "run")
    if flow:
        return toolbar(width, "up", "down", "add", "edit", "menu", "save", "run")
    if width < 68:
        return toolbar(width, "add", "find", "wire", "menu", "save", "run")
    return toolbar(width, "add", "nodes", "wire", "edit", "menu", "save", "run")


def grant(width):
    ends = [5, 10, 10 + (width - 10) // 2, width] if width < 30 else ()
    return toolbar(width, "back", "grant", "scroll", "scroll", ends=ends)


def choices(width, flow):
    """Yield each possible first touch and the action under the next Down."""
    home = canvas(width, flow)
    right = width // 2
    left = width // 4
    if width >= 32 and right - left < 10:
        left = right - 10
    yield "back", toolbar(width, "back", ends=[width // 4]), home
    for action in ["place", "cut"]:
        yield action, toolbar(width, "cancel", action, ends=[left, right]), home
    yield "apply", toolbar(width, "back", "apply", "up", "down"), home
    start = tuple(["start" if name == "run" else name for name in line] for line in home)
    active = tuple(["view" if name == "run" else name for name in line] for line in home)
    yield "start", start, active
    if flow:
        return

    # The six rightmost cells of the first line are reserved for live Stop.
    header = (["header"] * (width - 6) + ["stop"] * 6,)
    yield "stop", header, header
    narrow = width < 30
    detail = toolbar(width, "back", "up", "down", "allow", "withdraw",
                     ends=[5, (width - 7) // 2, width - 12, width - 6, width] if narrow else ())
    approved = toolbar(width, "back", "up", "down", "withdrawOnly",
                       ends=[5, (width - 1) // 2, width - 6, width] if narrow else ())
    revoke = toolbar(width, "back", "revoke", "up", "down",
                     ends=[5, 12, 12 + (width - 12) // 2, width] if narrow else ())
    yield "allow", detail, grant(width)
    yield "withdraw", detail, revoke
    yield "withdrawOnly", approved, revoke
    for listing in [
        toolbar(width, "back", "refresh", ends=[5 if narrow else width // 4, width]),
        toolbar(width, "back", "refresh", "up", "down",
                ends=[5, 13, 13 + (width - 13) // 2, width] if width < 32 else ()),
    ]:
        yield "grant", grant(width), listing
        yield "revoke", revoke, listing
    yield "scroll", grant(width), grant(width)


def confirmations(width, height, flow):
    """Paint each request type, its confirmation and the following screen."""
    receipt = toolbar(width, "back", "up", "down")
    for row, buttons in enumerate(toolbar(width, "back", "clear", "saveKey")):
        for x, kind in enumerate(buttons):
            if kind == "saveKey":
                yield kind, x, height - 2, receipt[row][x], receipt[row][x]
    if flow:
        return

    # Every visible slot can initiate a decision. A request occupies the
    # full list width. Project equivalent positions inside each half.
    menu_width = min(width, 56)
    left = (width - menu_width) // 2
    menu = range(left, left + menu_width)
    bar = toolbar(width, "back", ends=[width // 4])
    live = [["header"] * (width - 6) + ["stop"] * 6, ["header"] * width]
    for request, buttons in QUESTIONS.items():
        top = toolbar(width, *buttons)
        panel = [*top, *([["-"] * width] * (height - 4)), *bar]
        for slot in range((height - 5) // 2):
            for y in [2 + 2 * slot, 3 + 2 * slot]:
                for x in menu:
                    column = width // 2 - int(x < width // 2)
                    yield request, column, y, panel[y][x], None
        if request == "open":
            ends = [width // 4, width // 2, 2 * width // 3, 5 * width // 6, width]
            path = toolbar(width, "back", "applyPath", "up", "down", "clear",
                           ends=ends if width < 30 else ())
            for row, cells in enumerate(path):
                for x, kind in enumerate(cells):
                    if kind == "applyPath":
                        yield kind, x, height - 2, panel[-2 + row][x], None

        for y, cells in enumerate(top):
            for x, kind in enumerate(cells):
                if kind == "-":
                    continue
                success = "exit" if kind.endswith("Quit") else "header"
                failure = None
                if kind == "saveQuit":
                    failure = live[y][x]
                elif success != "exit":
                    failure = "header"
                yield kind, x, y, success, failure


def histories(kind, width, failure):
    # Deliver a motion away and back, or change terminal height while held.
    yield ("drag", "up")
    yield ("resize", "up")
    if kind in ("scroll", "saveQuit", "saveOpen", "discardQuit", "discardOpen"):
        yield ("retarget", "up")
    if kind == "stop":
        yield ("finish", "up")
    yield ("up", "down", "repeatUp")
    if failure is not None:
        yield ("up", "failed", "down", "repeatUp")
    if kind in ("allow", "withdraw", "withdrawOnly") and width == 22:
        yield ("up", "wider", "down", "repeatUp")
    if kind in ("start", "stop"):
        yield ("up", "ended", "down", "repeatUp")
        yield ("up", "down", "complete", "repeatUp")
    if kind == "start":
        yield ("up", "ended", "inspect", "back", "down", "repeatUp")


def replay(prefix, kind, after, failure, sequence, edges):
    """The next tap hits the new layout. No timing assumption groups taps."""
    hit = grab = kind
    phase, change, command = "held", "-", "-"

    def state():
        return "/".join((prefix, phase, change, grab, command))

    previous = state()
    for event in sequence:
        if event in ("drag", "resize"):
            grab = "-"
            change = event
        elif event == "retarget":
            if kind == "scroll":
                hit = "grant"
            else:
                pair = next(pair for pair in QUESTIONS.values() if kind in pair)
                hit = pair[1 - pair.index(kind)]
            change = event
        elif event in ("finish", "failed"):
            hit = "header" if event == "finish" else failure
            change = event
        elif event == "up":
            command = hit if grab == hit else "-"
            phase = "done" if command == "-" else "gap"
            grab = "-"
            hit = after
        elif event in ("wider", "ended", "complete"):
            change = "during" if event == "complete" else event
            if event == "wider":
                hit = "detail"  # the question was abandoned
            elif kind == "stop":
                hit = "header"
        elif event == "inspect":
            phase = "reading"
        elif event == "back":
            phase, change, hit = "gap", "viewed", "run"
        elif event == "down":
            phase = "repeat"
            grab = hit if hit in VISIBLE else "-"
        else:
            assert event == "repeatUp"
            phase, command, grab = "done", grab if hit == grab else "-", "-"
        current = state()
        edges.add((previous, event, current))
        previous = current


def enumerate_edges():
    edges = set()
    for width, height in [(22, 9), (32, 12), (38, 20), (124, 35)]:
        for flow in (False, True):
            cases = set(confirmations(width, height, flow))
            for kind, first, next_screen in choices(width, flow):
                for row, cells in enumerate(first):
                    for column, hit in enumerate(cells):
                        if hit == kind:
                            y = 0 if kind == "stop" else height - 2
                            cases.add((kind, column, y, next_screen[row][column], None))
            view = "flow" if flow else "canvas"
            for kind, x, y, after, failure in cases:
                prefix = f"{kind}/{width}/{view}/{x}/{y}"
                for actions in histories(kind, width, failure):
                    replay(prefix, kind, after, failure, actions, edges)
    return edges


if __name__ == "__main__":
    expected = enumerate_edges()
    actual = set()
    for line in Path(sys.argv[1]).read_text().splitlines():
        assert line.startswith("<<") and line.endswith(">>"), line
        actual.add(tuple(json.loads("[" + line[2:-2] + "]")))
    if actual != expected:
        raise SystemExit(f"unexpected {sorted(actual - expected)[:3]}, missing {sorted(expected - actual)[:3]}")
    states = {s for before, _, after in actual for s in (before, after)}
    print(f"Touch oracle  {len(states)} states, {len(actual)} labelled transitions agree")
