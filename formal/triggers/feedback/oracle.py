"""Reconstruct every session prefix from a transcript and a byte FIFO."""

from collections import Counter
from functools import lru_cache
import json
import sys


PACKETS = {
    "duplicate": 200, "conflict": 409, "busy": 429, "receipt_limit": 503,
    "unauthorized": 401, "unavailable": 503,
}
COUNTED = tuple(PACKETS)[:4]
STATUS = dict(PACKETS, accepted=202)
FRAMES = {"accepted": "12", "finished": "34", "stopped": "56"}
PROGRAM = [PACKETS, ["accepted"], PACKETS, ["finished"], ["stopped"]]


def describe(mode, events, output, pending, shown, failed=False):
    requests = "".join(str(tuple(PACKETS).index(e) + 1) for e in events if e in PACKETS)
    responses = "".join(str(STATUS[e]) for e in events if e in STATUS)
    worker = int("accepted" in events) + int("finished" in events)
    totals = Counter(events)
    counts = "".join(str(totals[e]) for e in COUNTED)
    summary = counts if "stopped" in events else ""
    written = str(len(output)) + ("!" if failed else "")
    return f"{mode}{len(events)}{requests}/{responses}/{worker}{counts}{shown}/{summary}/{output}{pending}/{written}"


def graph():
    expected = set()

    @lru_cache(None)
    def visit(mode, events=(), output="", pending="", shown="0000"):
        here = describe(mode, events, output, pending, shown)
        if pending:
            drained = visit(mode, events, output + pending[0], pending[1:], shown)
            expired = describe(mode, events, output, pending, shown, failed=True)
            expected.add((here, "flush", drained))
            expected.add((here, "deadline", expired))
        if len(events) == len(PROGRAM):
            return here
        totals = "".join(str(events.count(e)) for e in COUNTED)
        if mode == "H" and not pending and totals != shown:
            expected.add((here, "notice", here))  # Would block before the first byte.
            started = visit(mode, events, output + "7", "8", totals)
            expected.add((here, "notice", started))
        for event in PROGRAM[len(events)]:
            after = events + (event,)
            if event in FRAMES:
                job = visit(mode, after, output, pending + FRAMES[event], shown)
                expected.add((here, "job", job))
            else:
                replied = visit(mode, after, output, pending, shown)
                expected.add((here, "packet", replied))
        return here

    for mode in "HJ":
        visit(mode)
    return expected


def compare(path):
    expected = graph()
    actual = set()
    with open(path, encoding="utf-8") as stream:
        for line in stream:
            line = line.strip()
            if not (line.startswith("<<") and line.endswith(">>")):
                sys.exit(f"Unexpected feedback trace {line}")
            actual.add(tuple(json.loads("[" + line[2:-2] + "]")))
    if actual != expected:
        missing, extra = sorted(expected - actual), sorted(actual - expected)
        sys.exit(f"Feedback edges differ by {len(missing)} missing {missing[:3]} "
                 f"and {len(extra)} extra {extra[:3]}")
    states = {key for before, _, after in expected for key in (before, after)}
    print(f"Feedback oracle  {len(states)} states, {len(expected)} labelled transitions agree")


if __name__ == "__main__":
    compare(sys.argv[1])
