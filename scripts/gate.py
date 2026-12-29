#!/usr/bin/env python3
"""Run the checks that are due: `just verify` the quick ones, `just check` all.

Each check is a recipe in the justfile. One that passes leaves a note, named by
a hash of the files it reads, in the git directory that all worktrees share,
and is due again when one of those files changes: no hook, commit or agent
repeats it on the same content, here or in another worktree. CI starts without
notes, so it runs everything.
"""

import argparse
import fcntl
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


def output(*cmd, **kw):
    done = subprocess.run(cmd, capture_output=True, text=True, **kw)
    if done.returncode:
        sys.exit(f"{' '.join(cmd)}: {done.stderr}")
    return done.stdout


ROOT = Path(output("git", "rev-parse", "--show-toplevel").strip())
COMMON = output("git", "rev-parse", "--path-format=absolute", "--git-common-dir").strip()
NOTES = Path(COMMON, "plume-checks")
CI = bool(os.environ.get("CI"))
# A commit hook runs with GIT_DIR and GIT_INDEX_FILE set, which are not for a
# check that calls git itself.
GIT_ENV = output("git", "rev-parse", "--local-env-vars").split()
ENV = {k: v for k, v in os.environ.items() if k not in GIT_ENV} | {"CARGO_TERM_QUIET": "true"}

# --- What each check reads ---

# No build reads these, nor the Markdown at the top. They are input only to the
# checks that name them. Any other file outside crates/, a new one included, is
# input to every check.
APART = (".claude/", ".github/", ".vscode/", "corpus/", "docs/", "fuzz/", "scripts/")
APART_FILES = (".copier-answers.yml", ".pre-commit-config.yaml", "LICENSE", "deny.toml")
TESTS = re.compile(r"crates/[^/]+/tests/")


def shared(path):
    if "/" in path:
        return not path.startswith(("crates/", *APART))
    return path not in APART_FILES and not path.endswith(".md")


def code(path):
    """What building the crates reads: all but their tests."""
    return shared(path) or (path.startswith("crates/") and not TESTS.match(path))


# Test binaries that also read files outside their crate, and which files. They
# are whole binaries, since they are quick and a list of tests would go stale;
# nextest refuses a name that no longer exists.
OUTSIDE = {
    "binary(template_gate)": lambda p: (
        shared(p)
        or p in ("CHANGELOG.md", "CLAUDE.md")
        or p.startswith((".claude/", ".github/", "crates/", "docs/", "fuzz/", "scripts/"))
    ),
    "binary(cli_check) | binary(bundled)": lambda p: p.startswith(
        ("crates/plume-fmt/tests/corpus/", "docs/", "scripts/")
    ),
    "binary(shadow) | binary(stored) | binary(properties)": lambda p: p.endswith((".tcl", ".tm")),
}

# {recipe: whether it reads a path}. The quick ones run in this order,
QUICK = {
    "fmt": lambda p: shared(p) or p.endswith(".rs"),
    "lint": lambda p: shared(p) or (p.startswith("crates/") and p.endswith((".rs", ".toml"))),
    "test": None,  # Crate by crate: see test_units.
}
# these side by side,
SLOW = {
    "doctest": code,
    "docs": code,
    "deny": lambda p: (
        p.endswith(("Cargo.toml", "Cargo.lock", "deny.toml", "justfile"))
        and not p.startswith("fuzz/")
    ),
    "fuzz-build": lambda p: code(p) or p.startswith("fuzz/"),
    "corpus": lambda p: code(p) or p.startswith(("corpus/", "scripts/corpus.sh")),
}
# and this one alone, since it compares timings.
LAST = {"scaling": lambda p: code(p) or p.endswith("/tests/scaling.rs")}


def test_units():
    """{nextest filter: whether its tests read a path}: a crate's tests read the
    crate and the code of those it depends on."""
    meta = json.loads(output("cargo", "metadata", "--no-deps", "--format-version=1", cwd=ROOT))
    deps = {
        p["name"]: [d["name"] for d in p["dependencies"] if d.get("path")] for p in meta["packages"]
    }

    def reader(name):
        used, todo = set(), list(deps[name])
        while todo:
            if (dep := todo.pop()) not in used:
                used.add(dep)
                todo += deps[dep]
        own, libs = f"crates/{name}/", tuple(f"crates/{dep}/" for dep in used)
        return lambda p: shared(p) or p.startswith(own) or (p.startswith(libs) and code(p))

    return {f"package({name})": reader(name) for name in deps} | OUTSIDE


def snapshot():
    """The content of the working tree, {path: mode and blob}, without ignored files."""
    index = Path(
        output(
            "git", "rev-parse", "--path-format=absolute", "--git-path", "index", cwd=ROOT
        ).strip()
    )
    with tempfile.TemporaryDirectory() as tmp:
        env = os.environ | {"GIT_INDEX_FILE": f"{tmp}/index"}
        if index.exists():
            shutil.copy2(index, f"{tmp}/index")
        output("git", "add", "--all", cwd=ROOT, env=env)
        listing = output("git", "ls-files", "--stage", "-z", cwd=ROOT, env=env)
    entries = (line.split("\t", 1) for line in listing.split("\0") if line)
    return {path: blob for blob, path in entries}


def note(unit, reads, files):
    """The note that says `unit` passed on these files."""
    content = "".join(f"{files[path]} {path}\n" for path in sorted(files) if reads(path))
    name = re.sub(r"\W+", "-", unit).strip("-")
    return NOTES / f"{name}.{hashlib.sha256(content.encode()).hexdigest()[:20]}"


# --- Running them ---

# Lines of a failed run that say nothing about the failure, or that suggest an
# `#[allow]`, which this project doesn't take.
NOISE = re.compile(
    r"\s*($|─+$|std(out|err) ─+$|Nextest run ID|Starting \d+ tests |running \d+ tests?$"
    r"|failures:$|test .* \.\.\. FAILED$|test result: |note: run with `RUST_BACKTRACE"
    r"|You can update all `expect|env UPDATE_EXPECT|To update a single test"
    r"|= note: `-D |= help: (for further information|to override)"
    r"|error: (could not compile|test run failed|[Rr]ecipe ))"
)


def failure(recipe, text):
    """What an agent needs to fix it, with the rest in a file."""
    if CI:
        return f"{text}\n`just {recipe}` failed."
    log = NOTES / f"last-failure-{recipe}.txt"
    log.write_text(text)
    lines = [line[:400] for line in text.splitlines() if not NOISE.match(line)]
    if len(lines) > 60:
        lines = [*lines[:45], f"[{len(lines) - 60} more lines in {log}]", *lines[-15:]]
    return "\n".join([*lines, f"`just {recipe}` failed."])


class Gate:
    def __init__(self, force=False, stage=False):
        self.force, self.stage, self.files = force, stage, snapshot()
        self.ran, self.failed = [], []

    def due(self, name, reads):
        """The parts of a check that have not passed on this content."""
        units = test_units() if name == "test" else {name: reads}
        return {u: r for u, r in units.items() if self.force or not note(u, r, self.files).exists()}

    def run(self, name, reads):
        """Run a check if it is due."""
        if not (units := self.due(name, reads)):
            return
        began = time.monotonic()
        cmd = ["just", "fmt-check" if CI and name == "fmt" else name]
        if name == "test":
            cmd += ["-E", f"({' | '.join(units)}) - binary(scaling)"]
        done = subprocess.run(
            cmd, cwd=ROOT, env=ENV, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
        )
        if done.returncode:
            self.failed.append(failure(cmd[1], done.stdout))
            return
        if name == "fmt":
            self.restage()
        after = snapshot()
        for unit, unit_reads in units.items():
            passed = note(unit, unit_reads, self.files)
            if passed == note(unit, unit_reads, after):  # Its files are still those it ran on.
                passed.touch()
        self.ran.append(f"{name}{parts(units)} {time.monotonic() - began:.0f}s")
        if CI or sys.stdout.isatty():
            print("passed:", self.ran[-1], flush=True)

    def restage(self):
        """Go on with the formatted files, and put them into the commit being made."""
        before, self.files = self.files, snapshot()
        staged = output("git", "diff", "--cached", "--name-only", "-z", cwd=ROOT).split("\0")
        moved = [p for p in staged if p in self.files and self.files[p] != before.get(p)]
        if self.stage and moved:
            output("git", "add", "--", *moved, cwd=ROOT)


def parts(units):
    names = re.findall(r"\(([\w-]+)\)", " ".join(units))
    return f" ({', '.join(names)})" if names else ""


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument(
        "what",
        choices=["quick", "full", "due", "digest"],
        help="run the quick checks or all; say which are due; print a hash of the working tree",
    )
    parser.add_argument("--force", action="store_true", help="run every check, passed or not")
    parser.add_argument(
        "--stage", action="store_true", help="stage what formatting changes in staged files"
    )
    args = parser.parse_args()
    NOTES.mkdir(exist_ok=True)

    if args.what == "digest":
        print(hashlib.sha256(repr(sorted(snapshot().items())).encode()).hexdigest())
        return
    if args.what == "due":
        gate = Gate()
        for name, reads in (QUICK | SLOW | LAST).items():
            units = gate.due(name, reads)
            print(f"{name:11}", f"due{parts(units)}" if units else "passed")
        return

    # One gate at a time in all worktrees: two would slow each other down, and
    # often the second finds that the first has done its work.
    with open(NOTES / "lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        start, gate = time.monotonic(), Gate(args.force, args.stage)
        for name, reads in QUICK.items():
            if CI or not gate.failed:  # One CI run shows all that fails.
                gate.run(name, reads)
        if args.what == "full" and (CI or not gate.failed):
            with ThreadPoolExecutor() as pool:
                list(pool.map(gate.run, SLOW, SLOW.values()))
            for name, reads in LAST.items():
                gate.run(name, reads)
        for old in NOTES.iterdir():
            if old.name != "lock" and old.stat().st_mtime < time.time() - 30 * 86400:
                old.unlink(missing_ok=True)
    if gate.failed:
        sys.exit("\n\n".join(gate.failed))
    took = f"[{time.monotonic() - start:.0f}s]"
    if gate.ran:
        print(f"all passed: {', '.join(gate.ran)} {took}")
    else:
        print(f"nothing is due: this content has passed {took}")


if __name__ == "__main__":
    main()
