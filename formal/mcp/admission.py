"""Compare TLC with histories of one private store and one journal writer."""

import sys
from typing import NamedTuple

from oracle import compare


class Store(NamedTuple):
    destination: str
    original: int = 0
    backup: str = "empty"

    def key(self):
        record = ("pending", "approved", "held", "sent")[self.original]
        return f"{self.destination}-/{record}/{self.backup}"

    def outcomes(self):
        # Only the original lock can grant this identity. The copied bytes can
        # be read before or after the original has already finished dispatch.
        if self.original < 3:
            yield ("approve", "consume", "dispatch")[self.original], self._replace(
                original=self.original + 1
            )
        if self.backup == "empty" and self.original < 2:
            yield "copy", self._replace(backup="approved" if self.original else "pending")
        accessible = not self.destination.startswith("file") or self.original == 3
        if self.backup in ("pending", "approved") and accessible:
            action = "consume" if self.backup == "approved" else "approve"
            yield action, self._replace(backup="denied")


class Attempt(NamedTuple):
    op: str
    history: tuple = ()

    def key(self):
        # Project the event order to the cancellation window and the last
        # committed journal value. No mutable copy of either is maintained.
        path = self.history
        phase = "spent"
        stop = report = "none"
        record = "old"
        for event in path:
            if event == "cancel":
                stop = "early" if phase in ("spent", "waiting", "selected") else "late"
            elif event == "commit":
                record, phase = "initial", "active"
            elif event in ("success", "failed", "cancelled"):
                report, phase = event, "observed"
            elif event == "record":
                record, phase = report, "stored"
            elif event not in ("edit", "restore"):
                phase = event
        evidence = int("restore" in path or "edit" in path)
        return f"{self.op}{evidence}/{phase}/{stop}/{record}/{report}"

    def outcomes(self):
        path = self.history
        if "refused" in path or "record" in path:
            return

        def add(event):
            return Attempt(self.op, (*path, event))

        live = "cancel" not in path
        if live:
            yield "cancel", add("cancel")
        if "waiting" not in path:
            current = "restore" not in path
            if self.op != "create" and current:
                yield "restore", add("restore")
            yield "owner", add("waiting" if live and current else "refused")
        elif "commit" not in path:
            yield "fail", add("refused")
            if "writing" in path:
                yield "commit", add("commit")
            elif self.op == "create" and "selected" not in path:
                unchanged = "edit" not in path
                if unchanged:
                    yield "edit", add("edit")
                yield "confirm", add("selected" if live and unchanged else "refused")
            else:
                yield "admit", add("writing" if live else "refused")
        elif {"success", "failed", "cancelled"}.intersection(path):
            yield "record", add("record")
        elif "worker" in path:
            yield "observe", add("success")
            yield "observe", add("failed" if live else "cancelled")
        elif live:
            yield "launch", add("worker")
        else:
            yield "observe", add("cancelled")


def stores():
    return [Store(obj + pair) for obj in ("root", "directory", "file") for pair in ("12", "21")]


def attempts():
    return [Attempt(op) for op in ("create", "repair", "freeze", "hook")]


if __name__ == "__main__":
    compare(sys.argv[1], stores, Store.outcomes, "MCP copies")
    compare(sys.argv[2], attempts, Attempt.outcomes, "MCP admission")
