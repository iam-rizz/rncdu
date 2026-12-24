#!/usr/bin/env python3
"""Compare scan speed and memory of rncdu and ncdu on one directory.

usage: bench.py RNCDU_BINARY DIRECTORY [--runs N] [--threads N]
"""

import argparse
import os
import statistics
import subprocess
import time


def run(command):
    """Returns wall time in seconds and peak memory in bytes."""
    start = time.perf_counter()
    process = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    _, status, usage = os.wait4(process.pid, 0)
    elapsed = time.perf_counter() - start
    process.returncode = os.waitstatus_to_exitcode(status)
    if process.returncode != 0:
        raise SystemExit(f"{command[0]} failed with exit code {process.returncode}")
    return elapsed, usage.ru_maxrss * 1024


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("directory")
    parser.add_argument("--runs", type=int, default=10)
    parser.add_argument("--threads", default="12")
    args = parser.parse_args()

    common = ["-t", args.threads, "-o", "/dev/null", args.directory]
    commands = {
        "rncdu": [args.binary, *common],
        "ncdu": ["ncdu", "--ignore-config", "-0", "--exclude-kernfs", *common],
    }
    # The peak of a child includes the memory this script used before starting it,
    # so nothing large may be kept here.
    summary = subprocess.run(
        [args.binary, args.directory], capture_output=True, text=True, check=True
    )
    items = int(summary.stdout.split("Items:")[1].replace(",", ""))

    for command in commands.values():  # Warm the cache.
        run(command)
    results = {name: [] for name in commands}
    for _ in range(args.runs):  # Alternate, so that background load hits both.
        for name, command in commands.items():
            results[name].append(run(command))

    print(f"{items:,} items, {args.runs} runs, {args.threads} threads")
    for name, runs in results.items():
        times = [elapsed for elapsed, _ in runs]
        memory = max(peak for _, peak in runs)
        print(
            f"{name:6} median {statistics.median(times) * 1000:7.0f} ms"
            f"  min {min(times) * 1000:7.0f} ms"
            f"  peak {memory / 2**20:6.1f} MiB  {memory / items:5.0f} bytes/item"
        )


if __name__ == "__main__":
    main()
