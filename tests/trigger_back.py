"""Back from a trigger field must leave r mapped to Review, never Run."""

import argparse
import json
from pathlib import Path
import tempfile

from acceptance import ROOT, Screen
from browser_ui import keys
from graphics import Graphics
from mcp_stdio import isolated_env
from triggers_ui import ESC, replace, review


def back(ui, touch):
    if touch:
        # Wider text fields label this button Cancel.
        ui.tap("Cancel" if "Cancel" in ui.screen.display[-2] else "Back", last=True)
    else:
        ui.send(ESC)


def actions(ui):
    # The graph sample itself contains "Review a report". Check the actual
    # menu before pressing r so a regression cannot run even our test graph.
    rows = ui.screen.display
    assert "Trigger · weekday" in rows[0] and "Back" in rows[-2], ui.text()
    assert rows[2].split()[:2] == ["r", "Review"], ui.text()


def exercise(weave, root, screen, cols, rows):
    path = root / "report.json"
    original = (ROOT / "examples/triggers.json").read_bytes()
    tasks = [node["task"] for node in json.loads(original)["nodes"]]
    assert [task["kind"] for task in tasks] == ["json_input", "json_output"]
    assert "path" not in tasks[1]
    path.write_bytes(original)
    (root / "bin").mkdir()
    env = {**isolated_env(root), "PATH": str(root / "bin"), "TERM": "xterm-256color"}
    flags = ["--text"] if screen is Screen else []
    if cols < 124:
        flags.append("--mobile")
    with screen([weave, "edit", *flags, path], root, env, cols, rows) as ui:
        home = ui.screen.display[0]
        for touch in (False, True):
            for key, title in (("i", "Event input"), ("n", "Trigger ID"), ("e", "UTC cron")):
                keys(ui, "T1")
                actions(ui)
                keys(ui, key)
                assert title in ui.screen.display[0], ui.text()
                if key != "i":
                    replace(ui, "changed" if key == "n" else "0 0 * * *")
                if cols == 38 and touch:
                    for size in ((22, 9), (124, 35), (cols, rows)):
                        ui.resize(*size)
                        ui.frame()
                        assert title in ui.screen.display[0], ui.text()
                back(ui, touch)
                actions(ui)
                if not touch:
                    # Exercise the shortcut after Esc and the direct two-Back
                    # gesture without an intervening preview on touch.
                    review(ui, "07:15 UTC", "Event → event", touch=False, saved=True)
                    actions(ui)
                back(ui, touch)
                assert "Triggers · 2" in ui.screen.display[0], ui.text()
                ui.send(ESC)
                assert home == ui.screen.display[0] and "Menu" in ui.screen.display[-2], ui.text()
                assert path.read_bytes() == original
                assert not (root / "state" / "weave.sqlite3").exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", required=True, type=Path)
    weave = parser.parse_args().weave.resolve(strict=True)
    for screen in (Screen, Graphics):
        for cols, rows in ((22, 9), (38, 20), (124, 35)):
            with tempfile.TemporaryDirectory(prefix="weave-trigger-back-") as tmp:
                exercise(weave, Path(tmp).resolve(), screen, cols, rows)
            print(f"PASS {screen.__name__} {cols}×{rows} trigger Back keeps Review active")
