#!/usr/bin/env python3
"""Measure one local file → shell → file run per type. Requires FFmpeg."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import wave


ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def measure(weave, cwd, env, *args):
    # Capture outside the child and avoid a full pipe even on a large error.
    with tempfile.TemporaryFile() as log:
        start = time.monotonic()
        with subprocess.Popen([weave, *args, "--json"], cwd=cwd, env=env,
                              stdout=log, stderr=subprocess.STDOUT) as proc:
            _, status, usage = os.wait4(proc.pid, 0)
            proc.returncode = os.waitstatus_to_exitcode(status)
        wall = time.monotonic() - start
        log.seek(0)
        output = log.read()
    if proc.returncode:
        raise RuntimeError(output.decode(errors="replace"))
    report = json.loads(output)
    assert report["success"] and len(output) < 4096
    return report, {
        "elapsed_ms": round(1000 * wall, 2),
        "cpu_ms": round(1000 * (usage.ru_utime + usage.ru_stime), 2),
        "peak_rss_bytes": usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024),
    }


def exercise(weave, tmp):
    env = dict(os.environ, WEAVE_STATE_DIR=str(tmp / "state"))

    def ffmpeg(*args):
        subprocess.run(["ffmpeg", "-nostdin", "-loglevel", "error", *args],
                       cwd=tmp, check=True, timeout=90)

    (tmp / "image.png").write_bytes((ROOT / "docs/images/review.png").read_bytes())
    with wave.open(str(tmp / "audio.wav"), "wb") as audio:
        audio.setparams((1, 2, 48000, 96000, "NONE", "not compressed"))
        audio.writeframes(bytes(192000))
    ffmpeg("-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=12",
           "-vcodec", "mpeg4", "-q:v", "2", "video.mp4")

    graph = json.loads((ROOT / "examples/files.json").read_bytes())
    original, stream, copy = (node["task"] for node in graph["nodes"])
    for filename in ["image.png", "audio.wav", "video.mp4"]:
        source, target = tmp / filename, tmp / ("copy-" + filename)
        kind = source.stem
        original.update(path=filename, format=kind)
        stream.update(inputs={"original": kind}, output=kind)
        copy.update(path=target.name, format=kind)
        (tmp / "flow.json").write_text(json.dumps(graph))
        report, fresh = measure(weave, tmp, env, "run", "flow.json")
        expected = digest(source)
        assert digest(target) == expected
        value = report["nodes"]["copy"]["output"]
        assert value["bytes"] == target.stat().st_size and value["format"] == kind
        ffmpeg("-i", target, "-f", "null", "-")
        # A second independent run must stop at the existing output. Remove
        # both files so its writer can retry only from the committed snapshot.
        refused = subprocess.run([weave, "run", "flow.json", "--json"], cwd=tmp, env=env,
                                 capture_output=True, timeout=30)
        assert refused.returncode == 1 and digest(target) == expected
        failed = json.loads(refused.stdout)
        assert "already exists" in failed["nodes"]["copy"]["error"]
        source.unlink()
        target.unlink()
        run = failed["run_id"]
        again, retry = measure(weave, tmp, env, "retry", run, "--from", "copy")
        assert [again["nodes"][s]["attempt"] for s in ("original", "pass", "copy")] == [1, 1, 2]
        assert digest(target) == expected
        for completed in (report["run_id"], run):
            subprocess.run([weave, "forget", completed, "--json"], cwd=tmp, env=env,
                           stdout=subprocess.DEVNULL, check=True, timeout=15)
        assert not list((tmp / "state").glob("*.media"))
        yield {"format": kind, "bytes": value["bytes"], "sha256": expected,
               "run": fresh, "retry_after_deleting_source": retry}


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Python assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", type=Path, default=ROOT / "target/release/weave")
    weave = parser.parse_args().weave.resolve()
    with tempfile.TemporaryDirectory() as folder:
        print(json.dumps({"sha256": digest(weave), "platform": sys.platform,
                          "cases": list(exercise(weave, Path(folder)))}, indent=2))
