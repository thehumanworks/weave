"""Independently enumerate gate observations and two-client receipt histories."""

import json
import sys
from itertools import product
from typing import NamedTuple


def guards():
    changes = ("workspace", "source", "bytes")
    for ticket, image, stopped, reader in product(
        ("approved", "missing", "wrongTrigger"), ("original", *changes),
        (True, False), ("live", "gone")
    ):
        def state(phase, file=image, cancel=stopped, output=reader):
            saved = "original" if phase in ("pending", "dispatch", "stopped") else "none"
            return f"{ticket}/{phase}/{file}{'-' if cancel else '+'}{saved}/{output}"

        # Before check every combination is possible. After check only a
        # valid grant can reach the commit, but edits and stops can still race.
        stages = ["waiting", "probed"]
        if ticket == "approved":
            stages.extend(("checked", "pending"))
        for phase in stages:
            if reader == "live":
                yield state(phase), "disconnect", state(phase, output="gone")
            if not stopped:
                yield state(phase), "cancel", state(phase, cancel=True)
            if image == "original":
                for other in changes:
                    yield state(phase), "change", state(phase, file=other)

        outcome = "refused"
        if ticket == "approved":
            if image != "original":
                outcome = "disarmed"
                yield state(outcome), "restore", state("restored", "original")
                yield state("restored", "original"), "redeliver", state("refused", "original")
            elif not stopped:
                outcome = "checked"
            yield state("checked"), "abort", state("refused")
            yield state("checked"), "commit", state("pending")
            yield state("pending"), "dispatch", state("stopped" if stopped else "dispatch")
        yield state("waiting"), "probe", state("probed" if reader == "live" else "refused")
        yield state("probed"), "check", state(outcome)


class Event(NamedTuple):
    workspace: str = "one"
    source: str = "file"
    trigger: str = "run"
    kind: str = "hook"
    stamp: str = "100"
    body: str = "A"
    snapshot: str = "original"

    def scope(self):
        return self.workspace, self.source

    def key(self):
        return self.scope(), self.trigger, self.kind, self.stamp


def pairs():
    hook = Event()
    clock = Event(kind="clock")
    yield "clock", clock, clock
    yield "hook", hook, hook
    yield "minute", clock, clock._replace(stamp="101")
    yield "delivery", hook, hook._replace(stamp="101")
    yield "kind", hook, clock
    for field in ("source", "workspace", "trigger", "body", "snapshot"):
        yield field, hook, hook._replace(**{field: "different"})


# Derive which rows exist from what each worker has done. A forgotten
# result no longer has a runs entry, but the receipt still answers replays.
OCCUPIED = {"pending", "worker", "interrupted", "unknown"}
SAVED = OCCUPIED | {"done", "lost"}
RECEIPTS = SAVED | {"forgotten"}


def outcomes(events, states):
    active = {e.scope() for e, s in zip(events, states) if s in OCCUPIED}
    ledger = {e.key(): e.body for e, s in zip(events, states) if s in RECEIPTS}
    writer = "checked" in states
    for index, (event, state) in enumerate(zip(events, states)):
        def step(name, result):
            after = list(states)
            after[index] = result
            return name + str(index + 1), tuple(after)

        if state == "checked":
            yield step("abort", "refused")
            yield step("commit", "pending")
        if state == "busy" and event.scope() not in active:
            yield step("redeliver", "ready")
        if state in ("worker", "pending"):
            yield step("crash", "unknown" if state == "worker" else "interrupted")
        if writer:
            continue
        if state == "ready":
            if event.key() in ledger:
                result = "conflict" if ledger[event.key()] != event.body else "duplicate"
            elif event.scope() in active:
                result = "missed" if event.kind == "clock" else "busy"
            else:
                result = "checked"
            yield step("check", result)
        if state == "pending":
            yield step("dispatch", "worker")
        if state in ("worker", "pending"):
            yield step("finish", "done")
        if state == "worker":
            yield step("finish", "lost")
        if state in ("interrupted", "unknown"):
            yield step("repair", "done")
        if state in ("interrupted", "done", "lost"):
            yield step("forget", "forgotten")


def ledgers():
    def tag(status):
        return status + ("R" if status in RECEIPTS else "-") + ("J" if status in SAVED else "-")

    for name, first, second in pairs():
        def key(states):
            return "/".join((name, *map(tag, states)))

        pending = [("ready", "ready")]
        seen = set()
        while pending:
            current = pending.pop()
            if current in seen:
                continue
            seen.add(current)
            for action, successor in outcomes((first, second), current):
                yield key(current), action, key(successor)
                pending.append(successor)


def compare(label, path, rows):
    expected = set(rows)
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
        sys.exit(f"{label} edges differ: {len(missing)} missing {missing[:3]}, "
                 f"{len(extra)} extra {extra[:3]}")
    states = {item for source, _, dest in expected for item in (source, dest)}
    print(f"Trigger {label} oracle  {len(states)} states, {len(expected)} non-idle transitions agree")


if __name__ == "__main__":
    compare("guard", sys.argv[1], guards())
    compare("ledger", sys.argv[2], ledgers())
