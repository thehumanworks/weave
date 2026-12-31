"""Drive the saved blocked-step recovery path on real terminal pipes."""

import argparse
import json
import shutil
import tempfile
from pathlib import Path

from graphics import Graphics
from mcp_edit import EXAMPLES, PHONE
from mcp_handoff import Screen, cli, offline_env, receipts, visible_text

ESC = b"\x1b"


def failed_review(weave, cwd, *, both=False):
    env = offline_env(cwd)
    shutil.copyfile(EXAMPLES / "review.json", cwd / PHONE)
    cli(weave, cwd, env, "layout", PHONE)
    if both:
        # An empty local response fails the same output contract as a real
        # reviewer. The existing provider shim still records the invocation.
        (cwd / "claude.out").write_bytes(b"")
    saved = cli(weave, cwd, env, "run", PHONE, "--json", code=1, structured=True)
    assert saved["nodes"]["pi"]["status"] == "blocked", saved
    assert saved["nodes"]["codex"]["status"] == "failed", saved
    assert saved["nodes"]["claude"]["status"] == ("failed" if both else "succeeded"), saved
    return env, saved


def editor(weave, cwd, env, cols, rows, *, kitty):
    args = [weave, "edit", *([] if kitty else ["--text"]), cwd / PHONE]
    return (Graphics if kitty else Screen)(args, cwd, env, cols=cols, rows=rows)


def open_blocked(screen, saved):
    screen.send(b"u")
    screen.find(saved["run_id"][-8:])
    screen.send(b"\r")
    screen.find(f"Run · failed · r{saved['revision']}")
    screen.send(b"i")
    for _ in range(3):
        screen.send(b"\t")
    assert "pi / pi blocked" in visible_text(screen), screen.text()


def header_target(screen, name):
    for y, row in enumerate(screen.screen.display[:2]):
        x = row.lower().rfind(name.lower())
        if x >= 0:
            return x, y
    raise AssertionError(f"Missing archived action {name!r}\n{screen.text()}")


def follow_cause(screen, *, touch):
    target = header_target(screen, "Cause")
    if touch:
        screen.tap(target)
    else:
        screen.send(b"f")


def show_cause(screen, *, touch):
    follow_cause(screen, touch=touch)
    assert "codex / codex failed" in visible_text(screen), screen.text()


def check_archived_details(screen, saved):
    record = saved["nodes"]["codex"]
    remaining = {
        f"Attempt {record['attempt']}", record["stderr"].strip(),
        f"Run {saved['run_id']}", f"Revision {saved['revision']}",
    }
    for _ in range(24):
        text = visible_text(screen)
        remaining = {label for label in remaining if label not in text}
        if not remaining:
            screen.send(b"\x1b[H")
            return
        screen.send(b"\x1b[B")
    raise AssertionError((remaining, screen.text()))


def show_preview(screen, *, touch):
    target = header_target(screen, "Retry")
    if touch:
        screen.tap(target)
    else:
        screen.send(b"s")
    return target


def check_preview(screen, *, count=2, kept="diff, claude"):
    screen.find("Retry selected")
    text = visible_text(screen)
    count_kept = len(kept.split(", "))
    assert f"Run {count} · {count_kept} kept" in text, screen.text()
    assert f"Kept · {kept}" in text, screen.text()
    screen.find("Apply")


def back(screen, *, touch):
    if touch:
        screen.tap("Back", last=True)
    else:
        screen.send(ESC)


def close_panel(screen):
    # Escape may return an archived parent before returning to the canvas.
    for _ in range(3):
        screen.send(ESC)


def saved_view(weave, cwd, env, run_id):
    return cli(weave, cwd, env, "show", run_id, "--json", structured=True)


def unchanged(weave, cwd, env, saved, observed):
    assert saved_view(weave, cwd, env, saved["run_id"]) == saved
    assert receipts(cwd) == observed


def check_actions(weave, cwd, cols, rows, *, kitty, touch, apply):
    env, failed = failed_review(weave, cwd)
    observed = receipts(cwd)
    with editor(weave, cwd, env, cols, rows, kitty=kitty) as screen:
        if kitty:
            assert screen.image is not None
        open_blocked(screen, failed)
        if cols == 22:
            screen.find("claude ← claude.out")
            screen.find("codex ← codex.out")
            screen.find("Copy More")
        show_cause(screen, touch=touch)
        screen.find("Synthetic Codex")
        back(screen, touch=touch)
        assert "pi / pi blocked" in visible_text(screen), screen.text()

        show_cause(screen, touch=touch)
        check_archived_details(screen, failed)
        show_preview(screen, touch=touch)
        check_preview(screen)
        unchanged(weave, cwd, env, failed, observed)
        back(screen, touch=touch)
        assert "codex / codex failed" in visible_text(screen), screen.text()

        if not apply:
            unchanged(weave, cwd, env, failed, observed)
            close_panel(screen)
            return
        former_retry = show_preview(screen, touch=touch)
        check_preview(screen)
        screen.find("Run · codex, pi")
        screen.find("May repeat effects.")
        screen.send(b"\x1b[200~y\x1b[201~")
        apply_at = screen.find("Apply", last=True)
        screen.drag(apply_at, (0, 0))
        screen.pointer(*apply_at)
        screen.pointer(0, 0, "drag")
        screen.pointer(*apply_at, "drag")
        screen.pointer(*apply_at, "up")
        for _ in range(3):
            screen.tap(former_retry)
        check_preview(screen)
        unchanged(weave, cwd, env, failed, observed)

        if touch:
            screen.tap("Apply", last=True)
        else:
            screen.send(b"y")
        screen.wait_for("Run complete", timeout=8)
        # A second tap in the old Apply target should never stop a repair
        # or dispatch a new workflow, even when the first one is very fast.
        if touch:
            screen.tap((apply_at[0] + 2, apply_at[1]))
            screen.send(ESC)
    final = saved_view(weave, cwd, env, failed["run_id"])
    assert final["success"] and final["revision"] > failed["revision"], final
    for name in ("diff", "claude"):
        assert final["nodes"][name] == failed["nodes"][name]
    assert set(receipts(cwd)) == {"git-1", "claude-1", "codex-1", "codex-2", "pi-1"}
    assert len(cli(weave, cwd, env, "runs", PHONE, "--json", structured=True)) == 1


def check_round(weave, cwd, *, exhausted):
    # Follow a transitive dependency across skipped or blocked suffixes.
    env = offline_env(cwd)
    graph = json.loads((EXAMPLES / "repeat.json").read_bytes())
    graph["nodes"][0]["task"]["command"] = "printf draft"
    review = graph["nodes"][1]
    if exhausted:
        review["max_steps"] = 2
    review["task"]["command"] = (
        'if test "$WEAVE_STEP_ID" = "review/@2" && test "$WEAVE_ATTEMPT" = 1; '
        'then printf "失敗 β" >&2; exit 17; fi; printf OK'
    )
    (cwd / PHONE).write_text(json.dumps(graph))
    saved = cli(weave, cwd, env, "run", PHONE, "--json", code=1, structured=True)
    with editor(weave, cwd, env, 22, 9, kitty=exhausted) as screen:
        for key in (b"u", b"\r", b"i", b"\t", b"\t"):
            screen.send(key)
        follow_cause(screen, touch=True)
        screen.find("review/@2 · failed")
        screen.find("失敗 β")
        if exhausted:
            assert "Retry" not in screen.text(), screen.text()
            screen.send(b"s")
            screen.find("Node details")
        else:
            show_preview(screen, touch=True)
            check = visible_text(screen)
            assert "From review/@2 and downstream" in check, check
        close_panel(screen)
    unchanged(weave, cwd, env, saved, {})


def advance(weave, cwd, env, saved):
    repaired = cli(
        weave, cwd, env, "retry", saved["run_id"], "--from", "codex", "--revision",
        str(saved["revision"]), "--json", structured=True,
    )
    assert repaired["success"] and repaired["revision"] > saved["revision"], repaired
    return repaired, receipts(cwd)


def check_stale(weave, cwd, *, in_preview):
    env, old = failed_review(weave, cwd)
    with editor(weave, cwd, env, 22, 9, kitty=False) as screen:
        open_blocked(screen, old)
        show_cause(screen, touch=True)
        if in_preview:
            show_preview(screen, touch=True)
            check_preview(screen)
        repaired, observed = advance(weave, cwd, env, old)
        if in_preview:
            screen.tap("Apply", last=True)
        else:
            screen.tap(header_target(screen, "Retry"))
        screen.wait_for("Run changed", timeout=5)
        unchanged(weave, cwd, env, repaired, observed)
        close_panel(screen)


def release_after_resize(screen, target, cols, rows):
    screen.pointer(*target)
    screen.resize(cols, rows)
    screen.screen.resize(lines=rows, columns=cols)
    screen.pointer(*target, event="up")
    # Drain the release even if the SIGWINCH repaint arrived first.
    screen.send(b"\x1b[H")


def check_resize(weave, cwd):
    env, failed = failed_review(weave, cwd)
    observed = receipts(cwd)
    with editor(weave, cwd, env, 22, 9, kitty=False) as screen:
        open_blocked(screen, failed)
        show_cause(screen, touch=True)
        release_after_resize(screen, header_target(screen, "Retry"), 38, 20)
        assert "codex / codex failed" in visible_text(screen), screen.text()
        unchanged(weave, cwd, env, failed, observed)

        show_preview(screen, touch=True)
        check_preview(screen)
        release_after_resize(screen, screen.find("Apply", last=True), 22, 9)
        screen.find("Size changed")
        assert "Apply" not in screen.text()
        screen.send(b"y")
        screen.find("Size changed")
        unchanged(weave, cwd, env, failed, observed)
        screen.tap("Review again")
        check_preview(screen)
        unchanged(weave, cwd, env, failed, observed)
        close_panel(screen)


def check_multiple(weave, cwd):
    env, failed = failed_review(weave, cwd, both=True)
    observed = receipts(cwd)
    with editor(weave, cwd, env, 38, 20, kitty=False) as screen:
        open_blocked(screen, failed)
        follow_cause(screen, touch=True)
        screen.find("Failed inputs")
        screen.find("claude")
        screen.find("codex")
        screen.tap("codex")
        assert "codex / codex failed" in visible_text(screen), screen.text()
        check_archived_details(screen, failed)
        show_preview(screen, touch=True)
        check_preview(screen, count=1, kept="diff")
        unchanged(weave, cwd, env, failed, observed)
        close_panel(screen)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, required=True)
    weave = parser.parse_args().weave.resolve()
    cases = (
        ("phone-text", check_actions, {"cols": 22, "rows": 9, "kitty": False, "touch": True, "apply": True}),
        ("phone-kitty", check_actions, {"cols": 38, "rows": 20, "kitty": True, "touch": True, "apply": False}),
        ("desktop", check_actions, {"cols": 124, "rows": 35, "kitty": True, "touch": False, "apply": True}),
        ("stale-inspect", check_stale, {"in_preview": False}),
        ("stale-preview", check_stale, {"in_preview": True}),
        ("resize", check_resize, {}),
        ("multiple", check_multiple, {}),
        ("round", check_round, {"exhausted": False}),
        ("exhausted", check_round, {"exhausted": True}),
    )
    with tempfile.TemporaryDirectory(prefix="weave-recovery-path-") as directory:
        for name, test, options in cases:
            cwd = Path(directory) / name
            cwd.mkdir()
            test(weave, cwd, **options)
    print("PASS archived blocker navigation, selective confirmation and stale recovery")


if __name__ == "__main__":
    main()
