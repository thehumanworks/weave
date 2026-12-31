"""Enumerate real byte comparisons and two history stacks independently of TLC."""

from collections import deque
from dataclasses import dataclass, replace
import json
from pathlib import Path
import sys


FILES = {
    "O": b"base", "D": b"base + card", "Dw": b"base + card\n",
    "X": b"base + conflicting trigger", "missing": None, "invalid": b"{",
    "M": b"base + trigger + card", "M+": b"base + trigger + card + edit",
}
DISK = ("D", "Dw", "X", "missing", "invalid")


@dataclass(frozen=True)
class Editor:
    disk: str
    panel: str = "board"
    change: str = "same"
    viewed: str = "-"
    undo: tuple = ("O",)
    draft: str = "L"
    redo: tuple = ()
    expected: str = "O"

    def label(self):
        timeline = self.undo + (self.draft,) + self.redo[::-1]
        history = tuple((token, int(token.startswith("M") or (self.expected == "L" and i == 2)))
                        for i, token in enumerate(timeline))
        saved = "D" if self.expected == "Dw" else self.expected
        return (self.panel, self.disk, self.change, self.viewed, False,
                history, len(self.undo) + 1, self.expected, saved)

    def transitions(self):
        past_review = self.panel in ("editor", "saving", "diverged")
        changes = DISK + (("M", "M+") if past_review else ())
        edges = {file: ("disk", replace(self, disk=file)) for file in changes}
        if self.panel in ("saving", "diverged"):
            denied = ("refuse", replace(self, panel="editor"))
            edges["fail"] = denied
            publish = denied
            if FILES[self.disk] == FILES[self.expected]:
                publish = ("publish", replace(self, disk=self.draft, expected=self.draft, panel="editor"))
            edges.update(commit=publish, sync=publish)
        elif self.panel == "editor":
            edges.update(undo=("-", self), redo=("-", self))
            if self.undo:
                edges["undo"] = ("undo", replace(self, undo=self.undo[:-1],
                    draft=self.undo[-1], redo=self.redo + (self.draft,)))
            if self.redo:
                edges["redo"] = ("redo", replace(self, redo=self.redo[:-1],
                    draft=self.redo[-1], undo=self.undo + (self.draft,)))
            if self.expected == "L":
                edges["q"] = ("ask" if self.redo else "quit", self)
                return {key: edges[key] for key in ("undo", "redo", "q")}
            edges["q"] = ("quit" if self.expected == self.draft else "ask", self)
            if "+" not in self.draft:
                edges["edit"] = ("edit", replace(self, draft=self.draft + "+",
                    undo=self.undo + (self.draft,), redo=()))
            if self.draft in ("M", "M+"):
                waiting = "saving" if FILES[self.disk] == FILES[self.expected] else "diverged"
                edges["save"] = ("wait", replace(self, panel=waiting))
            else:
                for action in ("save", "delete", "rename"):
                    edges[action] = ("refuse", self)
                if self.draft == "L" and self.disk in ("D", "Dw"):
                    edges["compare"] = ("inspect", replace(self, panel="compare", viewed=self.disk))
        else:
            for key in ("same", "path", "draft", "busy"):
                edges[key] = ("context", replace(self, change=key))
            deny = ("reject", replace(self, panel="refused", viewed="-"))
            edges["y"] = ("-", self)
            if self.panel == "board":
                edges.update(compare=("reject", self), m=("-", self))
                if self.change == "same" and self.disk in ("D", "Dw", "X"):
                    edges["compare"] = ("inspect", replace(self, panel="compare", viewed=self.disk))
            else:
                panel = "editor" if self.expected != "O" else "board"
                edges["back"] = ("close", replace(self, panel=panel, change="same", viewed="-"))
                if self.panel == "refused":
                    edges["m"] = ("-", self)
                    return edges
                matches = self.change == "same" and FILES[self.disk] == FILES[self.viewed]
                if self.panel == "compare":
                    edges["m"] = deny
                    if matches:
                        edges["m"] = (("-", self) if self.viewed == "X"
                                      else ("arm", replace(self, panel="armed")))
                else:
                    assert self.panel == "armed"
                    edges.update(y=deny, encodeFail=deny)
                    if matches:
                        edges["y"] = ("apply", Editor(self.disk, panel="editor", expected=self.disk,
                                                      undo=("O", "L"), draft="M"))
        return edges


def replay(inputs, want):
    state = Editor("D")
    for key in inputs.split():
        op, state = state.transitions()[key]
    assert op == want, (inputs, state)
    return state


def witnesses():
    approve = "compare m y "
    for changed in ("path", "draft", "busy", "missing", "invalid", "X", "Dw"):
        for failed in (f"compare {changed} m ", f"compare m {changed} y "):
            assert replay(failed, "reject").draft == "L"
            after = failed + "same D m y "
            assert replay(after, "-") == Editor("D", panel="refused")
            assert replay(after + "back " + approve, "apply").draft == "M"
    assert replay("X compare m", "-").draft == "L"
    assert replay("compare m encodeFail", "reject") == Editor("D", panel="refused")
    for prior in ("", "save commit ", "edit save sync undo "):
        for branch in ("undo ", "undo undo ", "undo edit ", "undo undo edit "):
            refused = replay(approve + prior + branch + "save", "refuse")
            assert refused.disk == refused.expected
    assert replay(approve + "save Dw commit", "refuse").disk == "Dw"
    assert replay(approve + "Dw save D commit", "publish").disk == "M"
    assert replay(approve + "undo redo save fail", "refuse") == replay(approve, "apply")
    assert replay(approve + "edit save sync undo save commit", "publish").disk == "M"
    assert replay(approve + "save commit edit save sync undo q", "ask").expected == "M+"
    assert replay(approve + "edit undo save commit redo save commit", "publish").disk == "M+"
    archived = approve + "undo "
    assert replay(archived + approve, "apply") == replay(approve, "apply")
    assert replay(archived + "compare m Dw y D y back redo", "redo") == replay(approve, "apply")


def tuples(value):
    return tuple(map(tuples, value)) if isinstance(value, list) else value


def compare(file):
    matching = Editor("L", panel="editor", expected="L", undo=("O", "L"))
    older = matching.transitions()["undo"][1]
    assert matching.draft == older.draft == "L"
    assert matching.transitions()["q"][0] == "quit" and older.transitions()["q"][0] == "ask"
    queue = deque([Editor("D"), Editor("Dw"), matching])
    visited, expected = set(), set()
    while queue:
        here = queue.popleft()
        if here in visited:
            continue
        visited.add(here)
        for key, (op, target) in here.transitions().items():
            expected.add((here.label(), key, op, target.label()))
            queue.append(target)
    actual = set()
    for line in Path(file).read_text().splitlines():
        raw = line.replace("<<", "[").replace(">>", "]").replace("FALSE", "false")
        actual.add(tuples(json.loads(raw)))
    if actual != expected:
        raise SystemExit(f"Missing {sorted(expected-actual)[:2]}\nUnexpected {sorted(actual-expected)[:2]}")
    print(f"Combine oracle  {len(visited)} states, {len(expected)} labelled transitions agree")


if __name__ == "__main__":
    witnesses()
    compare(sys.argv[1])
