"""Round-trip a local binary through the release packer. No publishing or signing."""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import release


def check(weave):
    with tempfile.TemporaryDirectory(prefix="weave-bundle-") as folder:
        work = Path(folder)
        source = work / "stage"
        (source / "bin").mkdir(parents=True)
        (source / "tests").mkdir()
        (source / "scripts").mkdir()
        (work / "dist").mkdir()
        shutil.copy2(weave, source / "bin/weave")
        for script in ("tests/mcp_stdio.py", "tests/trigger_start.py", "tests/trigger_confirm.py",
                       "tests/trigger_receipts.py", "scripts/try-trigger.py"):
            shutil.copy2(ROOT / script, source / script)
        shutil.copytree(ROOT / "examples", source / "examples")
        root = release.bundle(source, work / "dist" / "local.tar.gz")
        release.smoke(root)
        # The development checks have pyte. Keep release.py itself usable
        # from a builder with only the Python standard library.
        subprocess.run(
            [sys.executable, "-B", "tests/trigger_confirm.py", "--weave", "bin/weave"],
            cwd=root, timeout=40, check=True,
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weave", required=True, type=Path)
    check(parser.parse_args().weave.resolve())
