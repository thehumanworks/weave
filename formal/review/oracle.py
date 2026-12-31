"""Cross each interaction prefix with every one-field replacement of the saved row."""

import json
import sys
from dataclasses import dataclass, replace
from itertools import product


SAVED = dict(revision=2, header=0, workflow=0, inputs=0, kept=0, state=0, undo=0)
NEW = dict(SAVED, revision=4)
RESTORES = [dict(SAVED, **{key: 1}) for key in SAVED if key != "revision"]


@dataclass(frozen=True)
class View:
    operation: str
    phase: str
    row: dict
    eligible: bool
    response: str = "none"
    writes: int = 0

    def key(self):
        diff = [k for k in SAVED if SAVED[k] != self.row[k]]
        image = "new" if "revision" in diff else next(iter(diff), "same")
        permission = "+" if self.eligible else "-"
        return "/".join((self.operation, self.phase, image + permission,
                         self.response, str(self.writes)))


def interactions(op):
    # Build the operator script independently of the job and storage.
    typed = op.startswith("resolve")
    script = [("loaded", "preview", "none"), ("review", "apply", "none")]
    if typed:
        script.append(("typing", "confirm", "apply"))
    response = "typed" if typed else "apply"
    script.append(("sent", "claim", response))
    if not typed:
        script.append(("stopping", "claim", response))

    for (phase, event, answer), row, ok in product(script, [SAVED, NEW, *RESTORES], [True, False]):
        view = View(op, phase, row, ok, answer)
        if row == SAVED:
            yield view, "advance", replace(view, row=NEW)
            for copy in RESTORES:
                yield view, "replace", replace(view, row=copy)
        else:
            yield view, "restore", replace(view, row=SAVED)
        if ok:
            yield view, "disallow", replace(view, eligible=False)

        matches = row == SAVED and ok
        if event == "claim":
            yield view, "refuse", replace(view, phase="refused")
            yield view, event, replace(view, phase="owner" if matches else "refused")
            if not typed and phase == "sent":
                yield view, "stop", replace(view, phase="stopping")
        else:
            yield view, "cancel", replace(view, phase="cancelled")
            if event == "preview":
                yield view, event, replace(view, phase="review" if matches else "refused")
            elif event == "apply" and typed:
                yield view, event, replace(view, phase="typing", response="apply")
            else:
                yield view, event, replace(view, phase="sent", response=response)

    # With a live claim the source row cannot be swapped. Only fresh
    # creates a separate row, so it leaves the source evidence untouched.
    owner = View(op, "owner", SAVED, True, response)
    source = SAVED if op == "fresh" else NEW
    done = replace(owner, phase="done", row=source, writes=1)
    yield owner, "refuse", replace(owner, phase="refused")
    yield owner, "commit", done
    if source != SAVED:
        yield done, "restore", replace(done, row=SAVED)
    for row in [source, SAVED]:
        completed = replace(done, row=row)
        yield completed, "repeat", replace(completed, phase="repeat")
        peer = replace(completed, phase="peer")
        if row == SAVED:
            peer = replace(peer, row=source, writes=2)
        yield completed, "peer", peer


def compare(path):
    expected = set()
    for action in ("retry", "resume", "rollback", "fresh", "resolve", "resolveUndo"):
        for before, event, after in interactions(action):
            expected.add((before.key(), event, after.key()))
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
        sys.exit(f"Review edges differ: {len(missing)} missing {missing[:3]}, "
                 f"{len(extra)} extra {extra[:3]}")
    states = {state for start, _, end in expected for state in (start, end)}
    print(f"Review oracle  {len(states)} states, {len(expected)} non-idle transitions agree")


if __name__ == "__main__":
    compare(sys.argv[1])
