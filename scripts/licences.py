"""Write the licences of everything that is linked into a release binary.

    python3 -I scripts/licences.py TARGET > THIRD-PARTY-LICENSES.txt

TARGET is a musl one. The texts come from where the code comes from:

- the crates that `cargo tree` says are linked for TARGET, so no build or
  dev-dependency and no proc macro: the licence files in their sources, C
  sources in them included (mimalloc's);
- Rust's standard library and LLVM's libunwind: `share/doc/rust` of the
  toolchain, which rustup installs with the compiler;
- musl: `scripts/licences/musl-VERSION.txt`, the file COPYRIGHT of that
  release. Rust brings its own build of musl without its licence, so VERSION is
  read out of the toolchain's `libc.a`.

A text that isn't found is an error, never left out.
"""

import html.parser
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# The names of licence files, in any directory of a crate.
FILE = re.compile(r"(un)?(licen[sc]e|copying|copyright|notice)([-_.].*)?", re.IGNORECASE)

# What only the full text of a licence has.
TEXTS = {
    "Apache-2.0": "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
    "BSD-2-Clause": "Redistributions in binary form must reproduce",
    "BSD-3-Clause": "Neither the name",
    "ISC": "Permission to use, copy, modify, and/or distribute this software",
    "MIT": "Permission is hereby granted, free of charge, to any person",
    "Unicode-3.0": "UNICODE LICENSE V3",
    "Unlicense": "free and unencumbered software released into the public domain",
    "Zlib": "This software is provided 'as-is'",
}


def fail(message):
    sys.exit(f"licences: {message}")


def run(*command):
    return subprocess.run(
        command, cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8"
    ).stdout


def read(path):
    try:
        text = path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as error:
        fail(f"{path}: {error}")
    if not text.strip():
        fail(f"{path} is empty")
    return text


class Texts:
    """The licence texts, each of which is written once, under a number."""

    def __init__(self):
        self.numbers = {}

    def add(self, text):
        lines = [line.rstrip() for line in text.expandtabs().splitlines()]
        text = "\n".join(lines).strip("\n")
        return f"[{self.numbers.setdefault(text, len(self.numbers) + 1)}]"


def is_covered(expression, found):
    """Whether the texts `found` are those of a choice that the SPDX
    `expression` gives."""
    joined = " ".join(" ".join(found).split())
    tokens = re.findall(r"[()]|[^\s()]+", expression.replace("/", " OR "))

    def either():
        value = both()
        while tokens and tokens[0] == "OR":
            tokens.pop(0)
            value = both() or value
        return value

    def both():
        value = one()
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            value = one() and value
        return value

    def one():
        token = tokens.pop(0)
        if token == "(":
            value = either()
            tokens.pop(0)
            return value
        # An unknown licence, or a `WITH`, is for a person to look at.
        return token in TEXTS and TEXTS[token] in joined

    return either() and not tokens


def linked_crates(target):
    """The packages of other people that `target`'s binary is linked from."""
    tree = run(
        "cargo", "tree", "--locked", "--package", "plume", "--target", target,
        "--edges", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}",
    )  # fmt: skip
    linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    metadata = json.loads(
        run("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target)
    )
    packages = {(p["name"], "v" + p["version"]): p for p in metadata["packages"]}
    for crate in sorted(linked):
        if crate not in packages:
            fail(f"{' '.join(crate)} isn't in `cargo metadata`")
        if packages[crate]["source"] is not None:
            yield packages[crate]


def crate_entry(package, texts):
    name = f"{package['name']} {package['version']}"
    root = Path(package["manifest_path"]).parent
    files = sorted(
        Path(directory, file)
        for directory, _, names in os.walk(root)
        for file in names
        if FILE.fullmatch(file) and not file.endswith(".rs")
    )
    found = [read(file) for file in files]
    expression = package["license"] or ""
    if not expression or not is_covered(expression, found):
        fail(f"no licence text for {name} ({expression or 'no licence'}) in {root}")
    entry = [f"{name}: {expression}"]
    entry += [f"    {f.relative_to(root)} {texts.add(t)}" for f, t in zip(files, found)]
    return "\n".join(entry)


class Page(html.parser.HTMLParser):
    """The text of one of Rust's COPYRIGHT pages, its `<pre>`s as numbers."""

    def __init__(self, texts):
        super().__init__()
        self.texts = texts
        self.out = []
        self.pre = None
        self.style = False

    def handle_starttag(self, tag, attrs):
        if tag == "pre":
            self.pre = []
        self.style = tag == "style"

    def handle_endtag(self, tag):
        if tag == "pre":
            self.out.append("    " + self.texts.add("".join(self.pre)))
            self.pre = None
        self.style = False

    def handle_data(self, data):
        if self.pre is not None:
            self.pre.append(data)
        elif not self.style:
            self.out.append(data)

    def text(self):
        lines = (" ".join(line.split()) for line in "".join(self.out).splitlines())
        # A crate or a directory starts a paragraph.
        text = "\n".join(line for line in lines if line)
        return re.sub(r"\n(?=\N{PACKAGE} |File/Directory:)", "\n\n", text)


def standard_library(docs, texts):
    page = Page(texts)
    page.feed(read(docs / "COPYRIGHT-library.html"))
    text = page.text()
    for expected in ("The Rust Project Developers", "\N{PACKAGE} libc-", "\N{PACKAGE} hashbrown-"):
        if expected not in text:
            fail(f"COPYRIGHT-library.html doesn't name {expected!r}")
    names = ["Apache-2.0", "MIT", "BSD-2-Clause", "Unicode-3.0"]
    licences = [f"    {n} {texts.add(read(docs / 'licenses' / f'{n}.txt'))}" for n in names]
    return "\n".join([text, "", "The licences of its in-tree files:", *licences])


def llvm(docs, texts):
    page = Page(Texts())
    page.feed(read(docs / "COPYRIGHT.html"))
    block = re.search(r"File/Directory: src/llvm-project\n(?:(?:License|Copyright): .*\n)+", page.text())
    if not block:
        fail("COPYRIGHT.html doesn't name src/llvm-project")
    names = ["Apache-2.0", "LLVM-exception", "NCSA"]
    licences = [f"    {n} {texts.add(read(docs / 'licenses' / f'{n}.txt'))}" for n in names]
    return "\n".join([block[0].rstrip(), *licences])


def musl(sysroot, target, texts):
    library = sysroot / "lib/rustlib" / target / "lib/self-contained/libc.a"
    if not library.is_file():
        fail(f"{library} is missing: rustup target add {target}")
    versions = set(re.findall(rb"\0(\d+\.\d+\.\d+)\0", library.read_bytes()))
    if len(versions) != 1:
        fail(f"the version of musl isn't in {library}: {versions}")
    version = versions.pop().decode()
    file = ROOT / "scripts/licences" / f"musl-{version}.txt"
    if not file.is_file():
        fail(f"Rust now links musl {version}: put the COPYRIGHT of that release into {file}")
    return f"musl {version}: MIT\n    COPYRIGHT {texts.add(read(file))}"


def main():
    if len(sys.argv) != 2 or not sys.argv[1].endswith("-linux-musl"):
        fail("usage: licences.py TARGET, a musl one")
    target = sys.argv[1]
    sysroot = Path(run("rustc", "--print", "sysroot").strip())
    docs = sysroot / "share/doc/rust"
    texts = Texts()

    # A list, since two versions of a crate may be linked.
    crates = [crate_entry(p, texts) for p in linked_crates(target)]
    # The C library is what `libmimalloc-sys` wraps, under a licence of its own.
    if not any(e.startswith("libmimalloc-sys ") and "c_src/mimalloc/" in e for e in crates):
        fail("mimalloc's own licence isn't among those of libmimalloc-sys")
    sections = [
        ("Rust crates, with the C code in them", "\n\n".join(crates)),
        ("The C library", musl(sysroot, target, texts)),
        ("LLVM's libunwind", llvm(docs, texts)),
        ("The Rust standard library", standard_library(docs, texts)),
    ]

    out = [
        f"The plume binary for {target} contains the software below. A number in",
        "brackets is that of a licence text or notice at the end of this file. Rust's",
        "own list, the last, also names what its library uses on other systems and in",
        "its tests.",
    ]
    rule = "=" * 78
    for title, body in sections:
        out += ["", rule, title, rule, "", body]
    for text, number in texts.numbers.items():
        out += ["", rule, f"[{number}]", rule, "", text]
    sys.stdout.reconfigure(encoding="utf-8")
    print("\n".join(out))


main()
