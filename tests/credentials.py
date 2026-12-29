"""Exercise weave key on Linux with an isolated D-Bus and GNOME Keyring.

Needs Python 3.10+, dbus-daemon, dbus-send, gnome-keyring-daemon and secret-tool.
Run python3 -B tests/credentials.py --weave target/release/weave.
"""

import argparse
import os
import socket
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

FIRST = b"synthetic-first"
SECOND = b"synthetic-second"
OVERRIDE = b"synthetic-override"


@contextmanager
def daemon(env, *argv, data=b""):
    proc = subprocess.Popen(argv, env=env, stdin=subprocess.PIPE)
    try:
        proc.stdin.write(data)
        proc.stdin.close()
        yield proc
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def check(weave, home):
    # Never inherit the host session bus, keyring socket or user directories.
    path = home / "bus"
    env = {
        "HOME": str(home),
        "PATH": os.environ["PATH"],
        "XDG_RUNTIME_DIR": str(home),
        "DBUS_SESSION_BUS_ADDRESS": f"unix:path={path}",
    }

    def run(action, data=b"", override=None, *, success=True, contains=b""):
        child = env.copy()
        if override is not None:
            child["OPENAI_API_KEY"] = override.decode()
        p = subprocess.run(
            [weave, "key", action],
            check=False,
            input=data,
            capture_output=True,
            env=child,
            cwd=home,
            timeout=10,
        )
        output = p.stdout + p.stderr
        assert not any(value in output for value in (FIRST, SECOND, OVERRIDE)), "key leaked"
        assert (p.returncode == 0) == success and contains in output.lower(), (action, output)

    attrs = ["service", "weave.openai", "account", "OPENAI_API_KEY"]

    def stored():
        return subprocess.check_output(["secret-tool", "lookup", *attrs], env=env, timeout=3).strip()

    run("set", FIRST, success=False)
    assert not list(home.iterdir()), "unexpected file after failed storage"
    run("status", success=False)
    run("status", override=OVERRIDE, contains=b"environment")
    with socket.socket(socket.AF_UNIX) as silent_bus:
        silent_bus.bind(str(path))
        silent_bus.listen()
        run("status", success=False, contains=b"timed out")
    path.unlink()

    # No activation directories. The only service is our own temporary daemon.
    config = home / "bus.conf"
    config.write_text(
        f"<busconfig><type>session</type><listen>unix:path={path}</listen>"
        '<policy context="default">'
        '<allow own="*"/><allow send_destination="*"/><allow receive_sender="*"/>'
        "</policy></busconfig>"
    )
    with daemon(env, "dbus-daemon", "--nofork", f"--config-file={config}") as bus:
        for _ in range(100):
            if path.exists() or bus.poll() is not None:
                break
            time.sleep(0.03)
        assert bus.poll() is None and path.exists()
        with daemon(
            env,
            "gnome-keyring-daemon",
            "--foreground",
            "--unlock",
            "--components=secrets",
            data=b"disposable",
        ) as keyring:
            send = [
                "dbus-send",
                "--session",
                "--print-reply=literal",
                "--dest=org.freedesktop.secrets",
                "/org/freedesktop/secrets",
            ]
            for _ in range(100):
                alias = subprocess.run(
                    [*send, "org.freedesktop.Secret.Service.ReadAlias", "string:default"],
                    check=False,
                    env=env,
                    capture_output=True,
                    timeout=3,
                )
                if alias.returncode == 0 and b"/collection/" in alias.stdout:
                    break
                assert keyring.poll() is None
                time.sleep(0.03)
            else:
                raise RuntimeError("GNOME Keyring did not provide a default collection")

            run("status", contains=b"missing")
            run("set", FIRST)
            run("status", contains=b"stored")
            assert stored() == FIRST
            run("set", SECOND)
            assert stored() == SECOND
            run("status", override=OVERRIDE, contains=b"environment")
            run("status", override=b"", success=False)
            run("status", contains=b"stored")
            assert stored() == SECOND
            run("remove", override=OVERRIDE)
            run("remove")
            run("status", contains=b"missing")
            run("set", SECOND)
            subprocess.run(
                ["secret-tool", "store", "--label=duplicate", *attrs, "extra", "test"],
                input=FIRST,
                env=env,
                check=True,
                timeout=3,
            )
            run("status", success=False, contains=b"duplicate")
            run("remove", success=False, contains=b"duplicate")
            run("set", FIRST, success=False, contains=b"duplicate")
            subprocess.run(
                [
                    *send,
                    "org.freedesktop.Secret.Service.Lock",
                    f"array:objpath:{alias.stdout.decode().split()[-1]}",
                ],
                env=env,
                check=True,
                capture_output=True,
                timeout=3,
            )
            run("status", success=False, contains=b"unlock")
            run("remove", success=False, contains=b"unlock")
            run("set", FIRST, success=False, contains=b"unlock")
            run("status", override=OVERRIDE, contains=b"environment")

    for entry in home.rglob("*"):
        if entry.is_file() and not entry.is_symlink():
            data = entry.read_bytes()
            assert not any(value in data for value in (FIRST, SECOND, OVERRIDE)), "plaintext key on disk"


if __name__ == "__main__":
    if sys.platform != "linux":
        raise SystemExit("requires Linux Secret Service")
    parser = argparse.ArgumentParser()
    parser.add_argument("--weave", type=Path, default=Path("target/debug/weave"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir="/tmp") as temp:
        check(args.weave.resolve(strict=True), Path(temp))
    print("PASS isolated Secret Service, overrides, locked and stalled stores")
