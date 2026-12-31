"""Compare TLC's input transitions with an independently enumerated UI."""

from collections import deque
from dataclasses import dataclass
import json
from pathlib import Path
import sys

END = b"\x1b[201~"
LIMIT = 4 * 1024 * 1024
MAX_STORED = LIMIT + len(END) + 1
BYTES = {chr(b) if b != 27 else "ESC": bytes([b]) for b in END + b"y"}
DELIMITER = ["ESC", "[", "2", "0", "1", "~"]
BUTTONS = ("Grant", "Copy")


@dataclass(frozen=True)
class Screen:
    page: str
    gesture: str = "-"
    stored: int = 0
    suffix: bytes = b""

    def label(self):
        return self.page, self.gesture, self.stored, len(self.suffix)

    def frame(self):
        edges = {"gap": ("-", self)}
        for event, byte in BYTES.items():
            # Find the longest actual suffix, independently of the decoder's
            # next-byte comparison and ESC restart rule.
            candidate = self.suffix + byte
            if candidate.endswith(END):
                op = "oversize" if self.stored + 1 > LIMIT + len(END) else "paste"
                edges[event] = (op, Screen(self.page))
            else:
                n = max(i for i in range(len(END)) if candidate.endswith(END[:i]))
                size = min(self.stored + 1, MAX_STORED)
                edges[event] = ("-", Screen(self.page, self.gesture, size, END[:n]))
        return edges

    def transitions(self):
        if self.page == "done":
            return {}
        if self.stored:
            return self.frame()
        free = Screen(self.page)
        edges = {
            "begin": ("begin", Screen(self.page, self.gesture, LIMIT - len(END))),
            "key": ("key", free),
            "down": ("down", free),
            "up": ("up", self),
        }
        if self.page in BUTTONS:
            edges["down"] = ("down", Screen(self.page, "down"))
            if self.gesture == "down":
                edges["up"] = (self.page, Screen("done"))
        elif self.page == "choose":
            for key, op in (("s", "saveThen"), ("d", "discardThen")):
                failure = "fail" + key.upper()
                if key == self.gesture:
                    edges[key] = edges[failure] = ("blocked", self)
                else:
                    edges[key] = (op, Screen("board", key))
                    edges[failure] = ("failed", Screen("choose", key))
        else:
            assert self.page == "board"
            edges.update(resize=("resize", self), s=("save", Screen("done")),
                         d=("delete", Screen("done")))
            if self.gesture != "-":
                edges[self.gesture] = ("blocked", self)
        return edges


def replay(screen, *inputs):
    operations = []
    for event in inputs:
        op, screen = screen.transitions()[event]
        operations.append(op)
    return screen, operations


def can_finish(screen):
    if screen.stored:
        # Finish even after a partial prefix. The next ESC starts over.
        screen, _ = replay(screen, *DELIMITER)
        assert screen.stored == 0
    if screen.page in BUTTONS:
        assert replay(screen, "down", "up") == (Screen("done"), ["down", screen.page])
    elif screen.page in ("choose", "board"):
        for interrupt in ("key", "down"):
            for key in "sd":
                target, _ = replay(screen, interrupt, key)
                expected = "board" if screen.page == "choose" else "done"
                assert target.page == expected


def witnesses():
    for page in BUTTONS:
        for size in (0, 5, 6, 7, 18):
            body = ["y"] * size
            for split in range(1, len(DELIMITER)):
                tail = DELIMITER[:split] + ["gap"] + DELIMITER[split:]
                screen, ops = replay(Screen(page), "down", "begin", *body, *tail, "up")
                assert ops[2:-2] == ["-"] * (size + len(tail) - 1)
                assert ops[-2:] == ["paste" if size <= len(END) else "oversize", "up"]
                assert screen == Screen(page)
    for key in "sd":
        board = Screen("board", key)
        assert replay(Screen("choose"), key)[0] == board
        assert replay(board, key, "up", "resize", key, key) == (
            board, ["blocked", "up", "resize", "blocked", "blocked"])
        assert replay(Screen("choose"), "fail" + key.upper(), key)[1] == ["failed", "blocked"]


def explore():
    queue = deque(Screen(page) for page in (*BUTTONS, "choose"))
    visited, edges = set(), set()
    while queue:
        screen = queue.popleft()
        if screen in visited:
            continue
        visited.add(screen)
        can_finish(screen)
        for event, (op, target) in screen.transitions().items():
            edges.add((screen.label(), event, op, target.label()))
            queue.append(target)
    return len(visited), edges


def read(path):
    for line in path.read_text().splitlines():
        source, event, op, target = json.loads(line.replace("<<", "[").replace(">>", "]"))
        yield tuple(source), event, op, tuple(target)


if __name__ == "__main__":
    witnesses()
    count, expected = explore()
    actual = set(read(Path(sys.argv[1])))
    if actual != expected:
        raise SystemExit(f"Missing {sorted(expected-actual)[:3]}\nUnexpected {sorted(actual-expected)[:3]}")
    print(f"Decisions oracle  {count} states, {len(expected)} labelled transitions agree")
