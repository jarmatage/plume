#!/usr/bin/env python3
"""Measure how many typos plume catches: `just typos`, see corpus/README.md.

Puts one slip of the keyboard at a time into the flow scripts that
`scripts/corpus.sh orfs openlane` left in target/corpus/, checks the changed
file with the release build, and counts the slips that give a finding the file
didn't have. The slips depend on the scripts and the seed alone, so the figures
of two builds compare. It is run by hand, and no check reads it.
"""

import argparse
import json
import os
import random
import re
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
PLUME = TARGET / "release" / "plume"
# {tree: the directory that is checked}, as in scripts/corpus.sh.
TREES = {name: ROOT / "target/corpus" / name for name in ("orfs", "openlane")}
TREES["orfs"] /= "flow"
MODES = ("standard", "strict")

IN_PROC = "variable in a proc"
AT_TOP = "variable at top level"
BUILTIN = "built-in command"
OWN_PROC = "call of a project proc"
CLOSER = 'dropped ] } or "'
KINDS = (IN_PROC, AT_TOP, BUILTIN, OWN_PROC, CLOSER)

BUILTINS = set(
    "append array break catch close concat continue dict error exec expr file foreach format glob"
    " global incr info join lappend lindex list llength lsearch lsort open proc puts regexp regsub"
    " return set source split string switch upvar while".split()
)


class Script:
    """One file of a tree."""

    def __init__(self, tree, path):
        self.tree = tree
        self.name = str(path.relative_to(TREES[tree]))
        self.text = path.read_bytes().decode(errors="replace")


def sites(scripts):
    """{kind: [(script, start, end)]}: where a slip can go."""
    procs = defaultdict(set)
    for script in scripts:
        procs[script.tree] |= set(re.findall(r"^\s*proc\s+(\w+)", script.text, re.MULTILINE))
    found = defaultdict(list)
    for script in scripts:
        in_proc = False
        at = 0
        for line in script.text.splitlines(keepends=True):
            in_proc |= bool(re.match(r"\s*proc\s", line))
            if not line.lstrip().startswith("#"):
                for m in re.finditer(r"\$\{?(\w{3,})", line):
                    kind = IN_PROC if in_proc else AT_TOP
                    found[kind].append((script, at + m.start(1), at + m.end(1)))
                m = re.match(r"\s*(\w{3,})\b", line)
                if m and m[1] in BUILTINS | procs[script.tree]:
                    kind = BUILTIN if m[1] in BUILTINS else OWN_PROC
                    found[kind].append((script, at + m.start(1), at + m.end(1)))
                for m in re.finditer(r'[\]}"]', line):
                    found[CLOSER].append((script, at + m.start(), at + m.end()))
            if line.startswith("}"):
                in_proc = False
            at += len(line)
    return found


def slip(rng, word):
    """`word` with a letter left out, doubled, replaced, or swapped with the
    next, but for the first one."""
    at = rng.randrange(1, len(word))
    kind = rng.choice(("dropped", "doubled", "replaced", "swapped"))
    if kind == "dropped":
        return word[:at] + word[at + 1 :]
    if kind == "doubled":
        return word[: at + 1] + word[at:]
    if kind == "replaced":
        return word[:at] + rng.choice("abcdefghijklmnopqrstuvwxyz") + word[at + 1 :]
    return word[:at] + word[at + 1 : at + 2] + word[at] + word[at + 2 :]


def slips(scripts, seed, count):
    """At most `count` slips of each kind, [(kind, script, start, end, new)]:
    none makes a name that is anywhere in the scripts."""
    names = {name for script in scripts for name in re.findall(r"\w+", script.text)}
    found = sites(scripts)
    out = []
    for kind in KINDS:
        rng = random.Random(f"{seed} {kind}")
        seen = set()
        # Kinds with few sites get several slips at each.
        for _ in range(20 * count):
            if len(seen) == count or not found[kind]:
                break
            script, start, end = rng.choice(found[kind])
            new = "" if kind == CLOSER else slip(rng, script.text[start:end])
            key = (script.tree, script.name, start, new)
            if key in seen or new in names:
                continue
            seen.add(key)
            out.append((kind, script, start, end, new))
    return out


def findings(script, text, mode, home):
    """What plume finds in `text` at the place of `script`, without positions."""
    env = {k: v for k, v in os.environ.items() if k != "TCLLIBPATH"}
    env |= {"HOME": home, "XDG_CONFIG_HOME": home}
    config = ROOT / "corpus" / f"{script.tree}.toml"
    cmd = [PLUME, "check", "--no-cache", "--jobs", "1", "--mode", mode, "--config", config]
    cmd += ["--format", "json", "--stdin-filename", script.name, "-"]
    done = subprocess.run(  # noqa: PLW1510, the exit code is read below
        cmd, cwd=TREES[script.tree], env=env, input=text.encode(), capture_output=True, timeout=60
    )
    if done.returncode not in (0, 1):
        raise RuntimeError(f"{script.name}: plume failed: {done.stderr.decode(errors='replace')}")
    return Counter((f["rule"], f["message"]) for f in json.loads(done.stdout))


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--count", type=int, default=400, help="slips of each kind (400)")
    parser.add_argument("--seed", type=int, default=7, help="another seed, other slips (7)")
    parser.add_argument("--json", metavar="FILE", type=Path, help="write every slip there")
    args = parser.parse_args()

    scripts = [
        Script(tree, path)
        for tree, top in TREES.items()
        for path in sorted(top.glob("scripts/**/*.tcl"))
        if path.is_file()
    ]
    if {script.tree for script in scripts} != set(TREES):
        sys.exit("typos: no scripts; run `sh scripts/corpus.sh orfs openlane` first")

    jobs = slips(scripts, args.seed, args.count)
    with tempfile.TemporaryDirectory() as home, ThreadPoolExecutor(os.cpu_count()) as pool:
        used = {(script, mode) for _, script, *_ in jobs for mode in MODES}
        before = dict(
            zip(used, pool.map(lambda u: findings(u[0], u[0].text, u[1], home), used), strict=True)
        )

        def caught(job):
            _, script, start, end, new = job
            text = script.text[:start] + new + script.text[end:]
            return {
                mode: [
                    f"{rule} {message}"
                    for rule, message in findings(script, text, mode, home) - before[script, mode]
                ]
                for mode in MODES
            }

        results = list(zip(jobs, pool.map(caught, jobs), strict=True))

    print(f"{len(scripts)} scripts, seed {args.seed}\n")
    print("| Seeded typo | Slips | " + " | ".join(f"`{mode}`" for mode in MODES) + " |")
    print("| --- |" + " --- |" * (1 + len(MODES)))
    for kind in KINDS:
        of_kind = [found for job, found in results if job[0] == kind]
        shares = [sum(bool(found[m]) for found in of_kind) / max(len(of_kind), 1) for m in MODES]
        print(f"| {kind} | {len(of_kind)} | " + " | ".join(f"{s:.1%}" for s in shares) + " |")
    if args.json:
        rows = [
            {
                "kind": kind,
                "file": f"{script.tree}/{script.name}",
                "line": script.text.count("\n", 0, start) + 1,
                "offset": start,
                "written": script.text[start:end],
                "slip": new,
                "found": found,
            }
            for (kind, script, start, end, new), found in results
        ]
        args.json.write_text(json.dumps(rows, indent=1) + "\n")


if __name__ == "__main__":
    main()
