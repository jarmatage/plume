#!/usr/bin/env python3
"""Runs tcllib's own tests on its sources as they are and as plume formats them.

A formatting that changes what code does shows as a test that no longer
passes, which neither `verify` nor the fuzzer can see. Exits 0 when every test
file gives the same results in both trees, 1 with the differences when one
doesn't, 2 when it can't run.

Run it with `just formatted-suite`, which builds plume and fetches tcllib as
the corpus run does (corpus/README.md). It needs tclsh8.6. Arguments name the
modules to test; without any, all are.
"""

import os
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARBALL = ROOT / "target/corpus/tcllib-2.0.tar.gz"
PLUME = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release/plume"

# How long a test file may take, in seconds. One that takes longer on the
# original sources says nothing.
LIMIT = 60

# Test files whose results differ though the code does the same, and why.
KNOWN = {
    "docstrip/docstrip.test": "2.1 compares the text of docstrip.tcl",
    "textutil/patch.test": "2.1 to 2.3 patch the text of the module",
}

# Runs a test file as tcllib's own runner does, with tcltest loaded.
DRIVER = """
set argv [lassign $argv argv0]
package require tcltest
namespace import ::tcltest::*
source $argv0
"""

SUMMARY = re.compile(r"Total\s+(\d+)\s+Passed\s+(\d+)\s+Skipped\s+(\d+)\s+Failed\s+(\d+)")
FAILED = re.compile(r"^==== (\S+) .*FAILED$", re.M)


def fail(message):
    print(f"formatted-suite: {message}", file=sys.stderr)
    sys.exit(2)


def run_test(tree, test):
    """What the test file `test` of `tree` gives: its counts and the names of
    the tests that failed, or why it has none."""
    file = tree / test
    with tempfile.TemporaryDirectory(dir=tree.parent) as scratch:
        driver = Path(scratch) / "driver.tcl"
        driver.write_text(DRIVER)
        env = {"PATH": os.environ["PATH"], "HOME": scratch, "TMPDIR": scratch, "LC_ALL": "C.UTF-8"}
        # In a session of its own, so that what a test starts ends with it.
        process = subprocess.Popen(
            ["tclsh8.6", driver, file.name, "-tmpdir", scratch],
            cwd=file.parent,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        try:
            out, _ = process.communicate(timeout=LIMIT)
        except subprocess.TimeoutExpired:
            out = None
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait()
    if out is None:
        return "ran out of time"
    out = out.decode("utf-8", "replace")
    counts = SUMMARY.findall(out)
    if not counts:
        return "gave no summary"
    # tcltest prints the counts again, empty, when a file ends twice.
    total, passed, skipped, failed = (sum(map(int, column)) for column in zip(*counts))
    names = " ".join(sorted(set(FAILED.findall(out))))
    return f"{total} tests: {passed} passed, {skipped} skipped, {failed} failed {names}".rstrip()


def ran(result):
    return " tests: " in result


def compare(trees, test):
    """What `test` gives in each of `trees`, or only in the first if it has no
    result there."""
    was = run_test(trees[0], test)
    return (was, run_test(trees[1], test)) if ran(was) else (was, was)


def main():
    if not shutil.which("tclsh8.6"):
        fail("tclsh8.6 isn't on PATH")
    for needed in (PLUME, TARBALL):
        if not needed.exists():
            fail(f"{needed} is missing: run `just formatted-suite`")
    with tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="formatted-suite-") as scratch:
        scratch = Path(scratch)
        trees = [scratch / "original", scratch / "formatted"]
        for tree in trees:
            with tarfile.open(TARBALL) as tar:
                tar.extractall(tree, filter="data")
        formatted = subprocess.run(
            [PLUME, "format", "."],
            cwd=trees[1],
            env={"PATH": "", "HOME": str(scratch), "XDG_CONFIG_HOME": str(scratch)},
            capture_output=True,
            text=True,
        )
        print(formatted.stderr.strip().splitlines()[-1])
        if " reformatted" not in formatted.stderr:
            fail("plume format did nothing")

        modules = trees[0] / "tcllib-2.0/modules"
        tests = sorted(p.relative_to(trees[0]) for p in modules.rglob("*.test"))
        if sys.argv[1:]:
            tests = [t for t in tests if t.parts[2] in sys.argv[1:]]
        if not tests:
            fail("no such module")
        with ThreadPoolExecutor(max(1, (os.cpu_count() or 2) - 2)) as pool:
            results = list(pool.map(lambda test: compare(trees, test), tests))
        different = 0
        for test, (was, now) in zip(tests, results):
            if was != now:
                # Tests that use a port or the time fail now and then beside
                # others: only what differs again, alone, counts.
                was, now = compare(trees, test)
            name = test.relative_to("tcllib-2.0/modules").as_posix()
            if was == now:
                continue
            if name in KNOWN:
                print(f"{name}: differs as expected: {KNOWN[name]}")
                continue
            different += 1
            print(f"{name}\n  original:  {was}\n  formatted: {now}")
    count = sum(ran(was) for was, _ in results)
    late = [str(test) for test, (was, _) in zip(tests, results) if was == "ran out of time"]
    if late:
        print("Ran out of time:", *late, sep="\n  ")
    print(
        f"{count} of {len(tests)} test files ran, {different} differ unexpectedly; "
        f"{len(late)} ran out of time, {len(tests) - count - len(late)} gave no summary "
        "(most of them are parts of others)."
    )
    if not count:
        fail("no test file ran")
    sys.exit(1 if different else 0)


if __name__ == "__main__":
    main()
