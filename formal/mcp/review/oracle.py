"""Enumerate terminal input histories and perturb concrete bytes at every cut."""

import json
import sys
from functools import lru_cache
from itertools import product

# The unselected ticket sorts first, regardless of the local order.
HERE = ("/project", 83, "phone.json")
SCOPE = {"edit": HERE, "repair": HERE, "foreign": ("/other", 180, "phone.json")}
SOURCE = b'{"version":1,"nodes":[],"edges":[]}'
RUN = (4, b"retained review")
ORIGINAL = dict(workspace=HERE, editor=SOURCE, dirty=False, disk=SOURCE,
                run=RUN, alive=True, payload=b"requested", time=1, inode=2008)
ALTER = {
    "workspace": {"workspace": ("/project", 84, "phone.json")},
    "editor": {"editor": SOURCE + b" "},
    "dirty": {"dirty": True},
    "bytes": {"disk": SOURCE + b"\n"},
    "revision": {"run": (5, RUN[1])},
    "evidence": {"run": (4, b"other review")},
    "bit": {"approved": True},
    "expiry": {"time": 3600},
    "retired": {"alive": False},
    "payload": {"payload": b"changed"},
    "version": {"inode": 2009},
}


@lru_cache(maxsize=None)
def permissions(ticket, status, choice, change):
    seen = dict(ORIGINAL, approved=(status == "approved"))
    now = {**seen, **ALTER.get(change, {})}
    same = SCOPE[ticket] == now["workspace"]
    clean = not now["dirty"] and now["editor"] == now["disk"] == SOURCE
    applicable = now["run"] == RUN if ticket == "repair" else now["disk"] == SOURCE
    confirm = same and (choice == "withdraw" or (clean and applicable))
    active = now["alive"] and now["time"] < 3600 and now["payload"] == seen["payload"]
    lock = active and now["approved"] == seen["approved"] and now["inode"] == seen["inode"]
    # The request can be delivered after a local approval. Recovery checks
    # retained evidence rather than the bytes of the currently open file.
    return confirm, lock, same and applicable and active


def scripts():
    # A complete interaction chooses a rendered row and a direction,
    # optionally repeats the first gesture, then confirms or abandons.
    complete = []
    for status, choice in [("pending", "grant"), ("pending", "withdraw"),
                           ("approved", "withdraw")]:
        complete.extend([(status, choice), (status, choice, "again")])
    browse = [(), ("pending",), ("approved",)] + complete
    exits = [p + ("cancel",) for p in browse]
    for review, echo in product(complete, [(), ("echo",)]):
        exits.append(review + ("confirm", "publish") + echo + ("finish",))
    # A failed reload still ends the interaction. A repeated final key
    # must be harmless even if the backing store has become readable again.
    for prefix, echo in product(browse, [(), ("echo",)]):
        ending = ("failed",) + echo + ("finish",)
        yield prefix + ending
        for cut in range(len(prefix) + 1):
            yield prefix[:cut] + ("reorder",) + prefix[cut:] + ending
    # Interrupt any browsing prefix by reloading, including a confirmation.
    for first, second in product([()] + [p + ("refresh",) for p in browse], exits):
        flow = first + second
        stop = flow.index("publish") if "publish" in flow else len(flow) - 1
        for at in range(-1, stop + 1):
            ordered = flow if at < 0 else flow[:at] + ("reorder",) + flow[at:]
            yield ordered
            boundary = ordered.index("refresh") + 1 if "refresh" in ordered else 0
            for cut in range(boundary, ordered.index(second[0], boundary) + 1):
                yield ordered[:cut] + ("version",) + ordered[cut:]
            if second == ("cancel",):
                continue
            start = ordered.index(second[0], len(first)) + 1
            for cut, change in product(range(start, len(ordered)), ALTER):
                yield ordered[:cut] + (change,) + ordered[cut:]


def replay(history, edges):
    ids = ["foreign", "edit", "repair"]

    def first_local():
        return next(i for i in ids if SCOPE[i] == HERE)

    screen, phase, shown = "first", "list", first_local()
    ticket = status = choice = change = written = effect = "-"
    repeat = "-"

    def key():
        return "/".join((first_local(), screen, phase, ticket, status, choice + repeat,
                         change, written, effect))

    before = key()
    for step in history:
        if step == "reorder":
            if phase == "reply":
                return  # an earlier check refused before taking the store lock
            ids[1:] = reversed(ids[1:])
        elif step in ("refresh", "failed"):
            shown = first_local()
            screen = "moved" if shown == "repair" else "same"
            phase = "list"
            ticket = status = choice = repeat = "-"
            if step == "failed":
                screen, phase = "empty", "offline"
        elif step in ("pending", "approved"):
            _, same, _ = permissions(shown, step, "-", change)
            if same:
                phase, ticket, status = "detail", shown, step
            else:
                phase = "done"
        elif step in ("grant", "withdraw"):
            phase, choice = "ask", step
        elif step == "again":
            repeat = "+"
        elif step in ALTER:
            # One perturbation per history. No editing a blocked terminal,
            # flipping an approved bit again or disturbing a closed ticket.
            if phase in ("reply", "echo") and (step == "version" or written == "-" or choice != "grant"):
                return
            if step in ("revision", "evidence") and ticket != "repair":
                return
            if step == "bit" and (status == "approved" or written != "-"):
                return
            if step in ("editor", "dirty") and phase not in ("detail", "ask"):
                return
            if step == "workspace" and phase == "wait":
                return
            change = step
        elif step == "confirm":
            confirmed, _, _ = permissions(ticket, status, choice, change)
            phase = "wait" if confirmed else "reply"
        elif step == "publish":
            if phase == "reply":
                continue
            _, exact, _ = permissions(ticket, status, choice, change)
            written = ticket if exact else "-"
            phase = "reply"
        elif step == "echo":
            phase = "echo"
        else:
            assert step in ("cancel", "finish")
            phase = "done"
            if written != "-" and choice == "grant":
                _, _, current = permissions(ticket, status, choice, change)
                effect = written if current else "-"
        after = key()
        edges.add((before, step, after))
        before = after
        if phase == "done":
            return


def compare(path):
    expected = set()
    for history in scripts():
        replay(history, expected)
    actual = set()
    with open(path, encoding="utf-8") as stream:
        for line in stream:
            line = line.strip()
            if not (line.startswith("<<") and line.endswith(">>")):
                sys.exit(f"Unexpected operator trace {line}")
            actual.add(tuple(json.loads("[" + line[2:-2] + "]")))
    if expected != actual:
        missing, extra = sorted(expected - actual), sorted(actual - expected)
        sys.exit(f"Operator transitions differ. Missing {len(missing)} {missing[:3]}, "
                 f"extra {len(extra)} {extra[:3]}")
    states = {key for before, _, after in expected for key in (before, after)}
    print(f"Operator oracle  {len(states)} states, {len(actual)} labelled transitions agree")


if __name__ == "__main__":
    compare(sys.argv[1])
