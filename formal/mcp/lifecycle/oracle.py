"""Enumerate a server with one optional call and one output in transit."""

import json
import sys
from dataclasses import dataclass, replace


@dataclass(frozen=True)
class Call:
    worker: str = "ready"
    result: str | None = "reply"
    progress: str = "none"


@dataclass(frozen=True)
class Server:
    count: int = 0
    call: Call | None = None
    state: str = "open"
    output: str = "-"
    busy: bool = False
    late: bool = False

    def key(self):
        call = self.call or Call(worker="idle")
        cause = {"reply": "live", "timeout": "timeout", None: "cancel"}[call.result]
        stop = self.call and (self.state != "open" or cause != "live")
        tests = ("B" if self.busy else "-") + ("L" if self.late else "-")
        return "/".join((str(self.count), self.state, call.worker,
                         cause + ("+" if stop else "-"), call.progress, self.output, tests))

    def outcomes(self):
        c = self.call
        connected = self.state == "open"
        free = self.output == "-"
        if not free:
            yield "transfer", replace(self, output="-")
            yield "lost", replace(self, output="-", state="closing")
        if connected:
            yield "close", replace(self, state="closing")
        if not c:
            if connected and self.count < 2:
                yield "admit", replace(self, call=Call(), count=self.count + 1)
            if free and self.state == "closing":
                yield "exit", replace(self, state="exited")
            return

        def step(**changes):
            return replace(self, call=replace(c, **changes))

        if connected:
            if free and not self.busy:
                yield "busy", replace(self, busy=True, output="busy")
            if self.count == 2 and not self.late:
                yield "late", replace(self, late=True)
            if c.result:
                yield "cancel", step(result=None)
            if c.result == "reply":
                yield "timeout", step(result="timeout")

        # Only a still-expected ordinary result permits new work or progress.
        result = c.result if connected else None
        if c.worker == "ready" and result == "reply":
            yield "dispatch", step(worker="running")
        if c.worker == "running" and c.progress == "none":
            yield "observe", step(progress="pending")
        if c.worker != "done":
            yield "complete", step(worker="done")

        if c.progress == "pending":
            seen = step(progress="seen")
            if result != "reply":
                yield "progress", seen
            elif free:
                yield "progress", replace(seen, output=f"progress{self.count}")
        elif c.worker == "done":
            if not result:
                yield "drain", replace(self, call=None)
            elif free:
                yield "drain", replace(self, call=None, output=f"{result}{self.count}")


def compare(path):
    pending = [Server()]
    visited = set()
    expected = set()
    while pending:
        state = pending.pop()
        if state in visited:
            continue
        visited.add(state)
        for event, successor in state.outcomes():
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
        sys.exit(f"Lifecycle edges differ: {len(missing)} missing {missing[:2]}, "
                 f"{len(extra)} extra {extra[:2]}")
    print(f"MCP lifecycle oracle  {len(visited)} states, {len(expected)} non-idle transitions agree")


if __name__ == "__main__":
    compare(sys.argv[1])
