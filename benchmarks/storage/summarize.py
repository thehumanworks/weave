import csv
import statistics
import sys

groups = {}
for row in csv.DictReader(sys.stdin):
    groups.setdefault((row["steps"], row["output_kib"], row["store"]), []).append(row)

print("| Steps × KiB | Mode | Writes (ms) | Setup through close (ms) | Reopen and verify (ms) | Live / closed (KiB) |")
print("|---|---|---:|---:|---:|---:|")
for (steps, size, mode), rows in sorted(groups.items()):
    # Omit first run which includes the optional second-handle check on the smaller fixture.
    assert len(rows) == 9
    def median(key):
        return statistics.median(int(row[key]) for row in rows[1:])
    print(f"| {steps} × {size} | {mode} | {median('write_us')/1000:.2f} | {median('total_us')/1000:.2f} | {median('reopen_verify_us')/1000:.2f} | {median('live_kib'):.0f} / {median('closed_kib'):.0f} |")
