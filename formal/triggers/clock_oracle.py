"""Cross every feasible ticker observation and prior receipt set with TLC."""

import json
import re
import sys
from itertools import combinations, product
from pathlib import Path
from typing import NamedTuple

# Manual partitions around UTC boundaries, including the negative epoch side.
BUCKETS = {-2: (-61,), -1: (-60, -1), 0: (0, 59), 1: (60, 119), 2: (120, 179), 3: (180, 239)}
SAMPLES = {second: minute for minute, seconds in BUCKETS.items() for second in seconds}
MATCHING = (-1, 0, 2, 3)
LIMIT = 2
UNSET = -3


def preview(start):
    # Scan minute-of-hour fields independently, including the hour rollover.
    return [m for m in range(start + 1, start + 61) if m % 60 in (59, 0, 2, 3)][:3]


class Observation(NamedTuple):
    phase: str
    second: int
    high: int
    receipts: tuple
    start: int

    def key(self):
        slots = "".join(str(m) if m in self.receipts else "-" for m in MATCHING)
        times = [] if self.start == UNSET or self.phase == "sampled" else preview(self.start)
        dates = ", ".join(map(str, times))
        return (f"{self.phase}/{self.second}/{self.high}/{len(self.receipts)}/{slots}"
                f"/{self.start}/<<{dates}>>")


def feasible():
    for second, minute in SAMPLES.items():
        for phase in ("pinning", "checking", "verified"):
            yield Observation(phase, second, UNSET, (), UNSET)
        yield Observation("sampled", second, minute, (), minute)
    for start in BUCKETS:
        # Ready output can be delayed. Its date list belongs to the sample.
        for second in SAMPLES:
            yield Observation("start", second, start, (), start)
        yield from running(start)


def running(start):
    # Construct the state space directly, without running a ticker. At each
    # watermark any subset of earlier matching slots may have been admitted.
    for high in range(start, 4):
        past = [m for m in MATCHING if start < m <= high]
        for size in range(LIMIT):
            for saved, second in product(combinations(past, size), SAMPLES):
                if SAMPLES[second] <= high:
                    yield Observation("idle", second, high, saved, start)
                if high not in past or high in saved:
                    continue
                if second in BUCKETS[high]:
                    for phase in ("waiting", "busy", "conflict"):
                        yield Observation(phase, second, high, saved, start)
                    yield Observation("admit", second, high, saved + (high,), start)
                else:
                    yield Observation("stale", second, high, saved, start)


def outcomes(view):
    if view.phase == "pinning":
        for second in SAMPLES:
            yield "pin", view._replace(phase="checking", second=second)
    elif view.phase == "checking":
        yield "verify", view._replace(phase="verified")
    elif view.phase == "verified":
        for second, minute in SAMPLES.items():
            yield "sample", Observation("sampled", second, minute, (), minute)
    elif view.phase == "sampled":
        for second in SAMPLES:
            yield "ready", view._replace(phase="start", second=second)
    elif view.phase == "waiting":
        for result in ("busy", "conflict"):
            yield result, view._replace(phase=result)
        for second in SAMPLES:
            if second in BUCKETS[view.high]:
                yield "writer", view._replace(phase="admit", second=second,
                                              receipts=view.receipts + (view.high,))
            else:
                yield "writer", view._replace(phase="stale", second=second)
    elif len(view.receipts) < LIMIT:
        eligible = {minute for minute in MATCHING if minute > view.high}
        for second, minute in SAMPLES.items():
            phase = "waiting" if minute in eligible else "idle"
            yield "poll", view._replace(phase=phase, second=second, high=max(view.high, minute))


def compare(path):
    states = set(feasible())
    expected = set()
    for before in states:
        for label, after in outcomes(before):
            if after not in states:
                sys.exit(f"Infeasible oracle target {after}")
            expected.add((before.key(), label, after.key()))
    observed = set()
    with open(path, encoding="utf-8") as stream:
        for line in stream:
            line = line.strip()
            if not (line.startswith("<<") and line.endswith(">>")):
                sys.exit(f"Unexpected clock trace {line}")
            observed.add(tuple(json.loads("[" + line[2:-2] + "]")))
    if expected != observed:
        missing = sorted(expected - observed)
        extra = sorted(observed - expected)
        sys.exit(f"Clock edges differ: {len(missing)} missing {missing[:3]}, "
                 f"{len(extra)} extra {extra[:3]}")
    print(f"Clock oracle  {len(states)} states, {len(expected):,} labelled transitions agree")


def witnesses():
    # Seconds at entry, after pin, activation and ready. Check that a
    # forward change really reaches a durable writer, beyond a bad preview.
    cases = {
        "prePinForward": (-1, 0, 0, 0),
        "preCheckForward": (-1, -1, 0, 0),
        "splitForward": (-1, -1, -1, 0),
        "prePinBackward": (0, -1, -1, -1),
        "splitBackward": (0, 0, 0, -1),
    }
    for name, (entry, pin, sample, ready) in cases.items():
        trace = Path(name + ".log").read_text(encoding="utf-8")
        states = [dict(re.findall(r"^/\\ (\w+) = (.+)$", section, re.M))
                  for section in re.split(r"^State \d+: ", trace, flags=re.M)[1:]]
        phases = ["pinning", "checking", "verified", "sampled", "start"]
        times = [entry, pin, pin, sample, ready]
        if ready == 0:
            phases += ["waiting", "admit"]
            times += [0, 0]
        hidden = name in {"prePinForward", "splitForward"}
        shown = "<<2, 3, 59>>" if hidden else "<<0, 2, 3>>"
        if ([json.loads(s["phase"]) for s in states] != phases
                or [int(s["observed"]) for s in states] != times
                or int(states[4]["started"]) != sample
                or int(states[4]["high"]) != entry
                or states[4]["advertised"] != shown
                or states[-1]["admitted"] != ("{0}" if ready == 0 else "{}")):
            sys.exit(f"Unexpected {name} counterexample {states}")
    print("Clock startup witnesses  3 early admissions and 2 unreachable first slots")


if __name__ == "__main__":
    if sys.argv[1] == "--witnesses":
        witnesses()
    else:
        compare(sys.argv[1])
