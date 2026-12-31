"""Two different saved values must not produce identical reviews.

Exercise the edge where a space used to fit the wrapper but not the grid,
invisible Unicode, and copy rescue when the other file cannot be compared.
"""
import argparse
from pathlib import Path
import tempfile
import json

from draft_review import (
    BASE, PHONE, ESC, HOURLY, Screen, Graphics, canvas, keys, isolated_env, snapshot,
)


def collect(ui):
    frames = [ui.text()]
    for _ in range(48):
        ui.tap("Down", last=True)
        if ui.text() == frames[-1]:
            return frames
        frames.append(ui.text())
    raise AssertionError("short review did not reach its end")


def check_values(ui, path, graph, cols):
    n = {22: 10, 38: 18, 124: 70}[cols]
    prefix = "a" * n
    values = [prefix + "Z", prefix + " Z", prefix + "  Z", "He\u00adllo\u034f\ufe0f\U000e0100"]
    previous = []
    for value in values:
        graph["nodes"][0]["task"]["value"] = value
        path.write_text(json.dumps(graph))
        saved = snapshot(path)
        ui.send(b"O")
        review = collect(ui)
        ui.send(b"m")
        decision = collect(ui)
        assert snapshot(path) == saved
        if value != values[-1]:
            for prior, confirmation in previous:
                assert review != prior and decision != confirmation, "hidden ASCII space"
            previous.append((review, decision))
        else:
            for panels in (review, decision):
                text = "".join("".join(panels).split())
                for code in (r"\u00ad", r"\u034f", r"\ufe0f", r"\udb40\udd00"):
                    assert code in text, code
            keys(ui, "ys")
            assert json.loads(path.read_bytes()) == {**graph, "triggers": [HOURLY]}
            return
        ui.send(ESC)
        canvas(ui)


def rescue(ui, path, case):
    path.write_bytes(BASE if case == "taken" else b'{"version":1,"version":1}')
    saved = snapshot(path)
    ui.send(b"s")
    if case == "taken":
        ui.find("Name taken")
        point = ui.find("b c copy")
        ui.tap(point)
        ui.tap(point)
    else:
        ui.send(b"O")
        ui.find("Cannot compare")
        ui.find("Duplicate")
        assert "Combine" not in ui.text() and "Apply" not in ui.text()
        ui.send(ESC)
        keys(ui, "bc")
    assert snapshot(path) == saved and not path.with_name("copy.json").exists()
    ui.send(b"\r")
    assert snapshot(path) == saved
    original = {"version": 1, "nodes": [], "edges": []} if case == "taken" else json.loads(BASE)
    assert json.loads(path.with_name("copy.json").read_bytes()) == {**original, "triggers": [HOURLY]}


def trial(weave, screen, cols, rows, case):
    with tempfile.TemporaryDirectory(prefix="weave-literal-") as tmp:
        root = Path(tmp).resolve()
        path = root / PHONE
        graph = {"version": 1, "nodes": [
            {"id": "peer", "position": {"x": 0, "y": 0},
             "task": {"kind": "text_input", "value": "start"}},
        ], "edges": []}
        if case == "values":
            path.write_text(json.dumps(graph))
        elif case == "invalid":
            path.write_bytes(BASE)
        args = [weave, "edit", *(["--text"] if screen is Screen else []),
                *(["--mobile"] if cols < 124 else []), PHONE]
        env = {**isolated_env(root), "TERM": "xterm-256color", "PATH": str(root / "empty")}
        with screen(args, root, env, cols, rows) as ui:
            keys(ui, "Tsh")
            canvas(ui)
            if case == "values":
                check_values(ui, path, graph, cols)
            else:
                rescue(ui, path, case)
        assert not (root / "state/weave.sqlite3").exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", required=True, type=Path)
    weave = parser.parse_args().weave.resolve(strict=True)
    for screen in (Screen, Graphics):
        for cols, rows in ((22, 9), (38, 20), (124, 35)):
            for case in ("values", "taken", "invalid"):
                trial(weave, screen, cols, rows, case)
            print(f"PASS {screen.__name__} {cols}×{rows} exact review and copy rescue")
