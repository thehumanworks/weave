# Embedded workflow journal, 29 December 2026

For Weave I recommend bundled SQLite in WAL mode with synchronous=FULL. On macOS, set fullfsync=ON on each writer if an acknowledged intent needs a device flush request before an external action. The fastest row skips that stronger request. The WAL configuration permits separate inspection while running and uses less space for these fixtures. Keep the database on a local filesystem and preserve the WAL alongside the database while open. Serialize ownership of a run separately and keep transactions short. A committed intent without a terminal event may mean a side effect occurred. Database durability alone cannot decide whether a replay is safe.

Apple M3 Ultra, Darwin 27.4 arm64, local temporary directory. Release build with Rust 1.99.0. Versions selected for Weave's Rust 1.89 baseline from crate manifests. rusqlite 0.44.0, bundled libsqlite3-sys 0.41.0, SQLite 3.55.0. redb 4.1.0 in pure Rust. Later redb releases in this index require Rust 1.90 and may have different locking behavior.

Run from this directory with a C compiler, Rust and Python 3.

```sh
CARGO_TARGET_DIR=/tmp/weave-storage-build cargo run --locked --release > /tmp/weave-storage-results.csv
python3 summarize.py < /tmp/weave-storage-results.csv
```

Each trial creates a fresh local database, appends a small intent and then a padded success event per step in separate commits under sequential integer keys, closes the database, reopens it and checks every value byte for byte. No providers, serialization time or secondary indexes. The size column counts the whole padded success event. SQLite uses a prepared INSERT in autocommit with synchronous=FULL in all cases. The suffix -full adds fullfsync=ON. redb uses Durability::Immediate. No artificial delays or grouped commits.

Medians from eight measured trials per row after one warm-up. Store order rotates each trial. Live and closed sizes sum logical file lengths including sidecars at the end of writes and after close. Reopen includes verification and close on a warm filesystem cache. This measures single-writer overhead. No power loss or crash was simulated.

| Steps × KiB | Mode | Writes (ms) | Setup through close (ms) | Reopen and verify (ms) | Live / closed (KiB) |
|---|---|---:|---:|---:|---:|
| 20 × 32 | redb | 184.08 | 233.46 | 18.74 | 1428 / 1420 |
| 20 × 32 | sqlite-delete-full | 537.91 | 552.84 | 1.05 | 660 / 660 |
| 20 × 32 | sqlite-wal | 6.67 | 11.94 | 1.08 | 941 / 660 |
| 20 × 32 | sqlite-wal-full | 164.97 | 195.15 | 1.95 | 941 / 660 |
| 64 × 64 | redb | 599.56 | 644.26 | 21.31 | 14468 / 14468 |
| 64 × 64 | sqlite-delete-full | 1735.82 | 1749.78 | 3.25 | 4144 / 4144 |
| 64 × 64 | sqlite-wal | 26.97 | 31.46 | 1.88 | 7555 / 4144 |
| 64 × 64 | sqlite-wal-full | 574.35 | 605.71 | 2.63 | 7555 / 4144 |

The 20-step warm-up attempted a second handle after all commits with the writer still open. Each SQLite connection read all 40 rows. redb ReadOnlyDatabase::open returned DatabaseAlreadyOpen. This matches the redb 4.1 ReadOnlyDatabase documentation in src/db.rs. SQLite WAL allows readers to retain a snapshot while one writer commits, and independent writers still need contention handling. Long-lived readers may delay WAL recycling. redb permits readers through the same Database handle and keeps the build Rust-only. SQLite adds a C build dependency.
