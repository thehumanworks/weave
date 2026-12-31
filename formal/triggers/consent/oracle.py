"""Enumerate two ordered startup programs independently of the TLC relation."""

import json
import sys
from typing import NamedTuple


PROGRAMS = {
    "schedule": ("review", "prompt", "answered", "pin", "pinned", "ready"),
    "webhook": ("review", "prompt", "answered", "bearer", "token", "bind", "bound",
                "pin", "pinned", "ready"),
}
CHALLENGES = {"first": b"012345\n", "second": b"678901\n"}
# Synthetic comparison inputs after preflight. Formatting alone changes the bytes.
REVIEW = {
    "bytes": b'{"name":"offline"}', "cwd": "/work", "workspace": (1, 44),
    "source": "flow.json", "state": "/state",
}
CHANGES = {
    "bytes": REVIEW["bytes"] + b"\n", "cwd": "/moved", "workspace": (1, 45),
    "source": "other.json", "state": "/elsewhere", "trigger": "evening",
    "bounds": (1, None, 120, 4),
}
ENVIRONMENT = (*CHANGES, "raw", "background", "detached", "expired")


class Invocation(NamedTuple):
    kind: str
    session: str = "first"
    position: int = 0
    failed: bool = False
    change: str = "same"
    stopped: bool = False

    @property
    def stage(self):
        return "refused" if self.failed else PROGRAMS[self.kind][self.position]

    def key(self):
        program = PROGRAMS[self.kind]
        grant = self.session if self.position > program.index("prompt") else "-"
        # A failed local operation may also have used the reviewed settings.
        attempted = program[:self.position + int(self.failed)]
        used = "reviewed" if "bind" in attempted or "pin" in attempted else "-"
        status = self.change + ("-" if self.stopped else "+") + used
        return "/".join((self.kind, self.session, self.stage, grant, status))

    def advance(self, success):
        if success:
            return self._replace(position=self.position + 1)
        return self._replace(failed=True)

    def events(self):
        if self.change in (*CHANGES, "raw", "background", "detached", "journal"):
            yield "restore", self._replace(change="restored")
        if self.stage == "ready" and self.session == "first":
            yield "again", Invocation(self.kind, session="second")
        if self.stage in ("refused", "ready"):
            return
        if self.change == "same":
            for item in ENVIRONMENT:
                yield "change-" + item, self._replace(change=item)
            if self.stage == "pinned":
                yield "change-journal", self._replace(change="journal")
        if not self.stopped:
            yield "stop", self._replace(stopped=True)

        available = (not self.stopped and self.change not in
                     ("raw", "background", "detached", "expired"))
        if self.stage == "review":
            yield "show", self.advance(available)
        elif self.stage == "prompt":
            code = CHALLENGES[self.session]
            replies = {
                "exact": code, "extra": code[:-1] + b" \n", "blank": b"\n",
                "wrong": b"000000\n", "short": code[:-1], "eof": b"", "pipe": code,
            }
            if self.session == "second":
                replies["old"] = CHALLENGES["first"]
            for label, line in replies.items():
                device = "stdin" if label == "pipe" else "/dev/tty"
                accept = available and device == "/dev/tty" and line == code
                yield "answer-" + label, self.advance(accept)
        elif self.stage in ("bearer", "bind", "pin"):
            for result in ("ok", "fail"):
                yield self.stage + "-" + result, self.advance(result == "ok")
        else:
            webhook = self.kind == "webhook"
            original = dict(REVIEW, trigger="inbox" if webhook else "morning",
                            bounds=(1, 0 if webhook else None, 120, 3))
            live = original.copy()
            if self.change in CHANGES:
                live[self.change] = CHANGES[self.change]
            valid = available and live == original and self.change != "journal"
            yield "check", self.advance(valid)


def enumerate_programs():
    pending = [Invocation(kind) for kind in PROGRAMS]
    visited = set()
    while pending:
        current = pending.pop()
        if current in visited:
            continue
        visited.add(current)
        for action, successor in current.events():
            yield current.key(), action, successor.key()
            pending.append(successor)


def compare(path):
    expected = set(enumerate_programs())
    actual = set()
    with open(path, encoding="utf-8") as stream:
        for line in stream:
            line = line.strip()
            if not (line.startswith("<<") and line.endswith(">>")):
                sys.exit(f"Unexpected consent trace {line}")
            actual.add(tuple(json.loads("[" + line[2:-2] + "]")))
    if expected != actual:
        missing, extra = sorted(expected - actual), sorted(actual - expected)
        sys.exit(f"Consent edges differ: {len(missing)} missing {missing[:3]}, "
                 f"{len(extra)} extra {extra[:3]}")
    states = {key for before, _, after in expected for key in (before, after)}
    print(f"Consent oracle  {len(states)} states, {len(expected)} labelled transitions agree")


if __name__ == "__main__":
    compare(sys.argv[1])
