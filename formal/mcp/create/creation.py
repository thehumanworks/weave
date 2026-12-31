"""Check all TLC edges against two calls sharing a directory and one ticket."""

import sys
from typing import NamedTuple

from oracle import compare


# First server's directory and pin, then the ticket's target in /project.
SERVERS = {
    "directory": ("/project", None, "new.json"),
    "pinned": ("/project", "new.json", "new.json"),
    "pinnedOnly": ("/project", "new.weave", "new.weave"),
    "sibling": ("/project", "other.json", "new.json"),
    "elsewhere": ("/other", None, "new.json"),
    "excluded": ("/project", None, "new.weave"),
}
FILES = {None: "-", b'{"version":1}': "ours", b"racing writer": "human"}


class Trial(NamedTuple):
    server: str
    approved: bool
    calls: tuple = ((), ())
    entry: bytes = None
    writes: int = 0
    removals: int = 0

    @property
    def spent(self):
        return any("held" in path for path in self.calls)

    def key(self):
        ticket = "spent" if self.spent else ("approved" if self.approved else "pending")
        steps = [path[-1] if path else "waiting" for path in self.calls]
        name = FILES[self.entry] + ("w" if self.writes else "-") + ("r" if self.removals else "-")
        return "/".join([self.server, ticket, name, *steps])

    def outcomes(self):
        free = self.entry is None
        if free and not self.writes:
            yield "write", self._replace(entry=b"racing writer", writes=1)
        if not free and not self.removals:
            yield "remove", self._replace(entry=None, removals=1)

        for i, path in enumerate(self.calls):
            def step(status):
                updated = list(self.calls)
                updated[i] = (*path, status)
                return self._replace(calls=tuple(updated))

            if not path:
                cwd, pin, name = SERVERS[self.server]
                if i == 1:
                    cwd, pin = "/project", name
                allowed = name.endswith(".json") if pin is None else pin == name
                permitted = cwd == "/project" and allowed
                current = permitted and not self.spent and free
                yield "review", step("ready" if current else "refused")
            elif path[-1] == "ready":
                yield "claim", step("held" if self.approved and not self.spent else "refused")
            elif path[-1] == "held":
                yield "stop", step("stopped")
                yield "stage", step("staged" if free else "stopped")
            elif path[-1] == "staged":
                yield "stop", step("stopped")
                if free:
                    yield "publish", step("visible")._replace(entry=b'{"version":1}')
                else:
                    yield "publish", step("stopped")
            elif path[-1] == "visible":
                yield "reply", step("reply")
                yield "lost", step("lost")


def starts():
    return [Trial(server, granted) for server in SERVERS for granted in (True, False)]


if __name__ == "__main__":
    compare(sys.argv[1], starts, Trial.outcomes, "MCP create")
