#!/usr/bin/env python3
"""Compare what two builds of plume find, and what they cost.

    python3 scripts/compare.py BASE HEAD TREE [PATH...]

BASE and HEAD are two `plume` binaries. Each checks the PATHs (default: `.`) in
the directory TREE, in `standard` and in `strict`, and the findings that only
one of them has are printed, `-` for BASE's and `+` for HEAD's. A finding is the
same when everything `--format json` says of it is, its fix included. Exit 0
when they agree, 1 when they don't, 2 when a run fails.

With `--time N` nothing is compared: each build runs N times, in turn, and the
medians of CPU time, wall time and peak memory are printed. BASE runs twice in
each round, so that the second line shows how far two series of one binary are
apart; a difference between BASE and HEAD that isn't larger says nothing.

It is run by hand, and no check reads it. See corpus/README.md.
"""

import argparse
import json
import os
import subprocess
import sys
import time
from itertools import groupby
from pathlib import Path
from statistics import median

MODES = ("standard", "strict")


def fail(message):
    print(f"compare: {message}", file=sys.stderr)
    sys.exit(2)


def command(binary, mode, args):
    # A cache would hide a change in what is analyzed, and its cost.
    out = [str(binary), "check", "--no-cache", "--format", "json", "--mode", mode]
    if args.config:
        out += ["--config", str(args.config.resolve())]
    return out + args.paths


def findings(stream):
    """The findings of a run, one at a time: the output can be gigabytes long.

    The array is pretty-printed, so a finding starts and ends with a brace
    that two spaces indent; a line break in a string is escaped.
    """
    lines = []
    for line in stream:
        if line.startswith("  {"):
            lines = ["{"]
        elif line.startswith("  }"):
            yield json.loads("".join(lines) + "}")
        else:
            lines.append(line)


def place(finding):
    """What the output is sorted by."""
    start, end = finding["range"]["start"], finding["range"]["end"]
    return (
        finding["path"],
        (start["line"], start["column"]),
        (end["line"], end["column"]),
    )


def show(sign, finding):
    path, (line, column), _ = place(finding)
    message = finding["message"].replace("\n", "\\n")
    fix = f" [fix: {finding['fix']['message']}]" if "fix" in finding else ""
    print(f"{sign} {path}:{line}:{column}: {finding['severity']}: {finding['rule']} {message}{fix}")


def differences(base, head):
    """The findings that only one of two sorted streams has, with their sign."""
    streams = [groupby(findings(s), place) for s in (base, head)]

    def following(stream):
        key, group = next(stream, (None, ()))
        return key, list(group)

    (a, of_a), (b, of_b) = map(following, streams)
    while a is not None or b is not None:
        # The one that is behind goes first; `None` is the end.
        take_a = b is None or (a is not None and a <= b)
        take_b = a is None or (b is not None and b <= a)
        only_a = [f for f in of_a if not (take_b and f in of_b)] if take_a else []
        only_b = [f for f in of_b if not (take_a and f in of_a)] if take_b else []
        yield from (("-", f) for f in only_a)
        yield from (("+", f) for f in only_b)
        if take_a:
            a, of_a = following(streams[0])
        if take_b:
            b, of_b = following(streams[1])


def compare(args):
    different = False
    for mode in args.modes:
        runs = [
            subprocess.Popen(
                command(binary, mode, args),
                cwd=args.tree,
                stdout=subprocess.PIPE,
                encoding="utf-8",
            )
            for binary in (args.base, args.head)
        ]
        count = {"-": 0, "+": 0}
        for sign, finding in differences(*(run.stdout for run in runs)):
            show(sign, finding)
            count[sign] += 1
        for run in runs:
            # 1 says that there are findings.
            if run.wait() not in (0, 1):
                fail(f"{run.args[0]} failed with {run.returncode}")
        print(f"{mode}: {count['-']} only in BASE, {count['+']} only in HEAD", flush=True)
        different |= any(count.values())
    return int(different)


def measure(binary, mode, args):
    """CPU seconds, wall seconds and peak memory in MB of one run."""
    start = time.monotonic()
    run = subprocess.Popen(command(binary, mode, args), cwd=args.tree, stdout=subprocess.DEVNULL)
    _, status, usage = os.wait4(run.pid, 0)
    wall = time.monotonic() - start
    run.returncode = os.waitstatus_to_exitcode(status)
    if run.returncode not in (0, 1):
        fail(f"{binary} failed with {run.returncode}")
    return usage.ru_utime + usage.ru_stime, wall, usage.ru_maxrss / 1024


def measure_all(args):
    for mode in args.modes:
        series = {"BASE": [], "BASE again": [], "HEAD": []}
        for _ in range(args.time):
            series["BASE"].append(measure(args.base, mode, args))
            series["HEAD"].append(measure(args.head, mode, args))
            series["BASE again"].append(measure(args.base, mode, args))
        first = [median(column) for column in zip(*series["BASE"])]
        print(f"{mode}, median of {args.time}:")
        for name, runs in series.items():
            cells = []
            for column, base, unit in zip(zip(*runs), first, ("s CPU", "s wall", "MB")):
                value = median(column)
                cells.append(f"{value:9.2f} {unit} ({(value / base - 1) * 100:+5.1f}%)")
            print(f"  {name:<10} {'  '.join(cells)}", flush=True)
    return 0


def main():
    parser = argparse.ArgumentParser(description="Compare two builds of plume on a tree.")
    parser.add_argument("base", type=Path, metavar="BASE")
    parser.add_argument("head", type=Path, metavar="HEAD")
    parser.add_argument("tree", type=Path, metavar="TREE")
    parser.add_argument("paths", nargs="*", metavar="PATH")
    parser.add_argument("--time", type=int, metavar="N", help="measure N runs of each instead")
    parser.add_argument("--config", type=Path, help="the settings, as `plume check --config`")
    parser.add_argument(
        "--mode", action="append", dest="modes", choices=MODES, help="only this mode"
    )
    args = parser.parse_args()
    args.paths = args.paths or ["."]
    args.modes = args.modes or MODES
    args.base, args.head = args.base.resolve(), args.head.resolve()
    for binary in (args.base, args.head):
        if not os.access(binary, os.X_OK):
            fail(f"{binary} is no program")
    if not args.tree.is_dir():
        fail(f"{args.tree} is no directory")
    if args.time is not None and args.time < 1:
        fail("--time takes a number of at least 1")
    return measure_all(args) if args.time else compare(args)


if __name__ == "__main__":
    sys.exit(main())
