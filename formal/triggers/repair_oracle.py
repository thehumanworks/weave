"""Cross independent trigger row histories and derive ownership by source."""

import json
import sys
from itertools import product
from typing import NamedTuple

REPAIRS = {
    "failed": {"retry": "running", "rollback": "rolling_back"},
    "rollback_failed": {"hook": "rolling_back", "resolve": "rollback_interrupted"},
}
OUTCOMES = {
    "running": ("interrupted", "rolling_back", "failed", "closed"),
    "rolling_back": ("rollback_interrupted", "rollback_failed", "closed"),
    "interrupted": ("running", "rolling_back", "failed", "closed"),
    "rollback_interrupted": ("rolling_back", "rollback_failed", "closed"),
}


class State(NamedTuple):
    scope: str
    entry: str
    pin: str
    rows: tuple

    def key(self):
        receipt = "none" if self.rows[1][0] == "new" else "second"
        if self.entry == "fresh":
            receipt = "parent"
        return "/".join((self.scope, self.entry, receipt, self.pin, *self.rows[0], *self.rows[1]))

    def sources(self):
        return ("A", "A") if self.scope == "shared" else ("A", "B")


def states():
    # Enumerate every legal pair directly, including simultaneous requests
    # on two independent run locks. Only an occupied row uses a source slot.
    saved = [(status, "idle") for status in (*REPAIRS, *OUTCOMES, "closed")]
    saved += [(status, op) for status, actions in REPAIRS.items() for op in actions]
    for scope, entry in product(("shared", "apart"), ("delivery", "fresh")):
        for a, b in product(saved, [*saved, ("new", "idle"), ("new", entry)]):
            if scope == "shared" and a[0] in OUTCOMES and b[0] in OUTCOMES:
                continue
            yield State(scope, entry, "selected", (a, b))
            if entry == "delivery" and b[0] == "new":
                yield State(scope, entry, "restored", (a, b))
                pin = "changed" if b[1] == "delivery" else "disarmed"
                yield State(scope, entry, pin, (a, b))


def outcomes(before):
    if before.pin == "selected" and before.rows[1][1] == "delivery":
        yield "change", before._replace(pin="changed")
    if before.pin == "disarmed":
        yield "restore", before._replace(pin="restored")
    slots = {source for source, (row, _) in zip(before.sources(), before.rows) if row in OUTCOMES}
    for i, (row, op) in enumerate(before.rows):
        if row == "new" and before.pin == "disarmed":
            continue

        def step(name, status, action="idle", pin=before.pin):
            rows = list(before.rows)
            rows[i] = (status, action)
            return name + str(i + 1), before._replace(rows=tuple(rows), pin=pin)

        targets = {before.entry: "running"} if row == "new" else REPAIRS.get(row, {})
        if op == "idle":
            for action in targets:
                yield step("request", row, action)
            for status in OUTCOMES.get(row, ()):
                yield step("outcome", status)
        elif op == "delivery" and before.pin != "selected":
            pin = "disarmed" if before.pin == "changed" else before.pin
            yield step("write", row, pin=pin)
        else:
            yield step("write", row if before.sources()[i] in slots else targets[op])


def compare(path):
    legal = set(states())
    expected = set()
    for before in legal:
        for action, after in outcomes(before):
            if after not in legal:
                sys.exit(f"Infeasible recovery target {after}")
            expected.add((before.key(), action, after.key()))
    actual = set()
    with open(path, encoding="utf-8") as stream:
        for line in stream:
            line = line.strip()
            if not (line.startswith("<<") and line.endswith(">>")):
                sys.exit(f"Unexpected recovery trace {line}")
            actual.add(tuple(json.loads("[" + line[2:-2] + "]")))
    if actual != expected:
        missing = sorted(expected - actual)
        extra = sorted(actual - expected)
        sys.exit(f"Repair edges differ: {len(missing)} missing {missing[:3]}, "
                 f"{len(extra)} extra {extra[:3]}")
    print(f"Repair oracle  {len(legal)} states, {len(expected)} labelled transitions agree")


if __name__ == "__main__":
    compare(sys.argv[1])
