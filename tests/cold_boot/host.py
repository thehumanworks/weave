#!/usr/bin/env python3
import hashlib
import os
import re
import shutil
import socket
import stat
import struct
import subprocess
import tempfile
import threading
from pathlib import Path

if not __debug__:
    raise RuntimeError("Use Python with assertions enabled")
root = Path(__file__).resolve().parent
os.chdir(root)
binary = Path("weave")
mkfs = shutil.which("mke2fs") or "./mke2fs"


def clean(s):
    return re.sub(r"~nix~case~hack~[0-9]+(?=/|$)", "", str(s))


class Newc:
    def __init__(self, out):
        self.out = out
        self.i = 0

    def align(self):
        self.out.write(b"\0" * (-self.out.tell() % 4))

    def add(self, name, mode, data=b"", dev=(0, 0)):
        name = clean(name).lstrip("/").encode() + b"\0"
        self.i += 1
        if isinstance(data, str):
            data = data.encode()
        size = data.stat().st_size if isinstance(data, Path) else len(data)
        fields = [
            self.i,
            mode,
            0,
            0,
            2 if stat.S_ISDIR(mode) else 1,
            0,
            size,
            0,
            0,
            *dev,
            len(name),
            0,
        ]
        self.out.write(("070701" + "".join("%08x" % x for x in fields)).encode())
        self.out.write(name)
        self.align()
        if isinstance(data, Path):
            with data.open("rb") as f:
                shutil.copyfileobj(f, self.out)
        else:
            self.out.write(data)
        self.align()

    def tree(self, path):
        mode = path.lstat().st_mode
        if stat.S_ISDIR(mode):
            self.add(path, mode)
            for child in sorted(path.iterdir()):
                self.tree(child)
        elif stat.S_ISLNK(mode):
            self.add(path, mode, clean(os.readlink(path)))
        elif stat.S_ISREG(mode):
            self.add(path, mode, path)
        else:
            raise ValueError(str(path))


def build():
    python = Path("python3").resolve(strict=True)
    bb = Path("pkgsStatic.busybox").resolve(strict=True) / "bin"
    closure = subprocess.check_output(
        ["nix-store", "--query", "--requisites", python], text=True
    ).splitlines()
    init = f"""#!/bin/busybox sh
set -e
export PATH=/bin:{python}/bin
mount -t devtmpfs devtmpfs /dev
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mkdir -p /dev/shm /dev/pts
mount -t devpts devpts /dev/pts
mount -t tmpfs tmpfs /dev/shm
mount -t ext4 -o commit=600 /dev/vda /disk
mkdir -p /disk/test
chmod 755 /
chmod 1777 /tmp
chown 1000:1000 /disk/test
cd /disk/test
export HOME=/disk/test LANG=C.UTF-8 LC_ALL=C.UTF-8 PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
set +e
setuidgid 1000:1000 python3 /guest.py
echo "WEAVE_LINUX_RESULT $?"
poweroff -f
"""
    with open("initrd", "wb") as f:
        c = Newc(f)
        for directory in (
            "bin",
            "dev",
            "proc",
            "sys",
            "tmp",
            "disk",
            "nix",
            "nix/store",
        ):
            c.add(directory, 0o40755)
        c.add("dev/console", 0o20600, dev=(5, 1))
        c.add("bin/busybox", 0o100755, bb / "busybox")
        for tool in (
            "sh",
            "mount",
            "mkdir",
            "chmod",
            "chown",
            "setuidgid",
            "poweroff",
            "cat",
            "sleep",
        ):
            c.add("bin/" + tool, 0o120777, "busybox")
        for package in closure:
            c.tree(Path(package))
        c.add("crash-init", 0o100755, init)
        c.add("bin/weave", 0o100755, binary)
        c.add("guest.py", 0o100644, Path("guest.py"))
        c.add("TRAILER!!!", 0)


# One QEMU client. A write is immediately visible to reads, but durable only after FLUSH.
def disk(listener, path, stats):
    def read(size):
        b = bytearray()
        while len(b) < size:
            piece = s.recv(size - len(b))
            if not piece:
                raise EOFError
            b.extend(piece)
        return b

    data = bytearray(path.read_bytes())
    pending = []

    def send(fmt, *args):
        s.sendall(struct.pack(">" + fmt, *args))

    def get(fmt):
        return struct.unpack(">" + fmt, read(struct.calcsize(">" + fmt)))

    try:
        with listener.accept()[0] as s, path.open("r+b", buffering=0) as stable:
            send("8sQQI124x", b"NBDMAGIC", 0x420281861253, len(data), 1 | 4)
            while True:
                magic, flags, cmd, handle, offset, length = get("IHHQQI")
                assert (
                    magic == 0x25609513 and flags == 0 and offset + length <= len(data)
                )
                if cmd == 2:
                    break
                elif cmd == 0:
                    send("IIQ", 0x67446698, 0, handle)
                    s.sendall(data[offset : offset + length])
                    continue
                elif cmd == 1:
                    buf = read(length)
                    data[offset : offset + length] = buf
                    pending.append((offset, buf))
                    stats["writes"] += 1
                elif cmd == 3:
                    for start, buf in pending:
                        if os.pwrite(stable.fileno(), buf, start) != len(buf):
                            raise OSError("short disk write")
                    os.fsync(stable.fileno())
                    stats["flushes"] += 1
                    pending.clear()
                else:
                    raise ValueError(cmd)
                send("IIQ", 0x67446698, 0, handle)
    except (EOFError, ConnectionError):
        pass
    except BaseException as e:
        stats["error"] = repr(e)
    finally:
        stats["dropped"] = sum(len(buf) for _, buf in pending)
        stats["canary"] = any(b"DROP-ME-" * 512 in buf for _, buf in pending)


def boot(folder, stage, token):
    stats = dict(writes=0, flushes=0)
    sock = folder / f"s{stage}"
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
        listener.bind(str(sock))
        listener.listen(1)
        listener.settimeout(12)
        thread = threading.Thread(
            target=disk, args=(listener, folder / "disk.ext4", stats), daemon=True
        )
        thread.start()
        cmd = [
            "qemu-system-aarch64",
            "-machine",
            "virt,accel=hvf,highmem=on",
            "-cpu",
            "host",
            "-smp",
            "2",
            "-m",
            "2048",
            "-nic",
            "none",
            "-nographic",
            "-monitor",
            "none",
            "-no-reboot",
            "-kernel",
            "linuxPackages.kernel/Image",
            "-initrd",
            "initrd",
            "-append",
            f"console=ttyAMA0 rdinit=/crash-init panic=1 quiet loglevel=3 weave_stage={stage} weave_token={token}",
            "-drive",
            f"if=none,id=test,file=nbd:unix:{sock},format=raw,cache=writeback",
            "-device",
            "virtio-blk-pci,drive=test",
        ]
        proc = subprocess.Popen(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        )
        timer = threading.Timer(40, proc.kill)
        timer.start()
        terminated = False
        success = False
        try:
            for raw in proc.stdout:
                line = raw.decode(errors="replace").strip()
                print(line, flush=True)
                if line.startswith("CUT "):
                    token = line.split()[1]
                    proc.kill()
                    terminated = True
                    break
                if line == "WEAVE_LINUX_RESULT 0":
                    success = True
            proc.wait(timeout=5)
        finally:
            timer.cancel()
            proc.kill()
            proc.wait()
            thread.join(timeout=13)
        print("boot", stage, "exit", proc.returncode, stats, flush=True)
        assert not thread.is_alive() and "error" not in stats and stats["flushes"] > 0
        if stage < BOOTS:
            assert terminated and proc.returncode == -9 and stats["canary"]
        else:
            assert success and proc.returncode == 0
        return token


BOOTS = 13
print("weave SHA256", hashlib.sha256(binary.read_bytes()).hexdigest())
build()
with tempfile.TemporaryDirectory(dir="/tmp", prefix="weave-crash-vm-disk-") as tmp:
    folder = Path(tmp)
    path = folder / "disk.ext4"
    with path.open("xb") as f:
        f.truncate(128 * 1024**2)
    subprocess.run(
        [
            mkfs,
            "-q",
            "-t",
            "ext4",
            "-b",
            "4096",
            "-E",
            "lazy_itable_init=0,lazy_journal_init=0",
            str(path),
        ],
        check=True,
    )
    token = "start"
    for stage in range(1, BOOTS + 1):
        token = boot(folder, stage, token)
print("PASS")
