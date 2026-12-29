# Weave Linux cold-boot check

Run on an Apple Silicon Mac with HVF, QEMU (tested with 11.1.3), Nix and Python 3. Copy `host.py` and `guest.py` into a fresh private scratch directory, along with a trusted static Linux AArch64 binary named `weave`. The guest never gets a host mount, real block device or network interface. No provider credentials are needed. Run one copy per scratch directory.

Run these commands from the scratch directory. Omit `--offline` to fetch missing packages.

```sh
set -eu
ref=github:NixOS/nixpkgs/23bf3288d87fd6d46b0f2ef6e7050b770839f5d6
for name in linuxPackages.kernel pkgsStatic.busybox python3; do
    nix build --offline --out-link "$name" "$ref#legacyPackages.aarch64-linux.$name"
done
# Provide a native mke2fs on PATH, or link one into this directory.
e2=$(nix build --offline --no-link --print-out-paths "$ref#e2fsprogs.bin")
ln -s "$e2/bin/mke2fs" mke2fs
python3 -u host.py
```

The host builds a guest initramfs from the Linux Python closure, static BusyBox, Weave and the test script. It formats a new 128 MiB regular file with ext4 (4 KiB blocks) and deletes the file after the test. Each boot starts a fresh QEMU ARM64 machine with 2 vCPUs, 2 GiB RAM and a virtio-blk writeback disk. Linux 6.18.68 mounts ext4 with `commit=600` to limit unrelated background commits. Weave runs as UID 1000.

A local Unix-socket NBD server serves reads from a memory image. It writes dirty bytes to the backing file and calls fsync only on a guest FLUSH request. It advertises FLUSH and no FUA. At each cut the guest overwrites a preallocated control file with 4 KiB using O_DIRECT without a sync. On the serial CUT marker the host kills QEMU with SIGKILL, checks that this control write was in the pending queue and discards the queue. Each cold boot checks that the old control bytes returned. The guest performs an explicit sync only once to establish the fixture before layout.

Thirteen boots exercise three workflows on one disk.

1. Save missing positions with `weave layout`, record the resulting SHA-256, then cut power.
2. Match the SHA-256. Run a three-step chain, observe the second step writing the first step's typed output `42` to guest RAM, and cut power while the process is still alive.
3. Check the WAL exists before opening the database. Verify the original output, recorded intent and unknown second step. Verify that resume, retry, rollback and forget refuse the run. Supply a synthetic verified output with resolve, resume to success and cut power.
4. Verify that success and the downstream output survived. Start rollback, observe the second step's hook receiving its stored output and cut power while that hook is alive.
5. Verify the WAL, interrupted rollback, unknown hook and all four refusals. Confirm the hook with `--undone` and continue rollback. Verify the first hook gets `42` without repeating the second. Cut power.
6. Verify the rolled-back run and both hook records. Launch a new workflow from guest RAM with a 2,097,408-byte binary source. A deferred SQLite constraint rejects the first writer’s success transaction after it publishes the file. Cut power.
7. Confirm that the original media workflow and source disappeared from RAM. Compare the exported file and private media snapshot with the original bytes. Refuse replay, resolve the unknown writer with the exported file and resume. A competing file blocks the second writer. Remove that file deliberately, retry the second writer and cut power.
8. Verify the two public files, private snapshot and successful journal with attempt counts 1/1/2. Forget the run. Confirm the private media is gone and both public files still match. Start a three-round loop from guest RAM. Cut power when the second shell receives the first If decision’s false branch, `{"ok":false}`.
9. Check the WAL, saved decision and second round’s input after the workflow file disappears. Verify that `work/@2` awaits reconciliation and that resume and retry refuse to proceed. Resolve it with `{"ok":true}` and resume. Verify the shell did not run again, the true branch published the result and round three was skipped. Cut power.
10. Check both decisions, published output and attempt counts again. Open the original layout in `weave edit --text` on a PTY, duplicate it and cut power.
11. Check the duplicate byte for byte, rename it in the editor and cut power.
12. Check the renamed file and the absence of the old name. Delete the renamed file in the editor and cut power.
13. Verify both names are absent and the original layout remains intact. Exit cleanly.

The PTY checks wait for a complete frame after each key and verify the file changes while the editor is still running. The editor stores its Recent list in guest RAM so that saving shortcuts cannot flush the test disk.

Each reboot checks the workflow hash. Boots 3 through 13 also check SQLite integrity and foreign keys. Expect twelve exits of -9 with a dropped control write, one exit of 0 and a final PASS.

This is a synthetic crash model. It drops all writes since the last completed flush. It does not simulate torn sectors, reordered writes, lying storage hardware, a physical host outage, other filesystems or all possible interruption points. The shell effects are witnessed in guest RAM, and the operator decisions are synthetic. The test cannot prove external effects occurred exactly once.
