<p align="center">
  <img src="assets/plume.png" alt="The plume logo: an erupting volcano made of triangles" width="160">
</p>

# plume

[![CI](https://github.com/jarmatage/plume/actions/workflows/ci.yml/badge.svg)](https://github.com/jarmatage/plume/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

A Tcl 8.6 linter, formatter and language server, written in Rust.

- **Finds mistakes before the script runs:** syntax errors, wrong arguments,
  unknown variables, missing packages and more, in [33 rules](docs/rules.md).
- **Follows your project:** `source` and `package require` across files and
  repositories, with TclOO classes.
- **Stays quiet when unsure:** it would rather miss a mistake than report
  correct code.
- **Formats without changing a string value**, in one style.
- **Works in your editor**, with quick fixes, navigation, rename and completion.
- **One static binary.** Tcl isn't required.

plume is made with EDA flows in mind. It reads `.tcl`, `.tm`, `.sdc` and `.upf`
files and knows every Tcl 8.6 built-in, TclOO, and the packages that ship with
Tcl. Vendor commands (Innovus, Fusion Compiler) are unknown to it until you
describe them in a [signature file](docs/signatures.md).

## Install

Each [release](https://github.com/jarmatage/plume/releases) has a static binary
for Linux on `x86_64` and `aarch64`. It needs nothing from the host, however old
its glibc is. On `aarch64`, set `target` to `aarch64-unknown-linux-musl`:

```sh
target=x86_64-unknown-linux-musl
url=https://github.com/jarmatage/plume/releases/latest/download
curl -fLO "$url/plume-$target.tar.gz" -O "$url/plume-$target.tar.gz.sha256"
sha256sum --check "plume-$target.tar.gz.sha256"
tar -xzf "plume-$target.tar.gz"
mkdir -p ~/.local/bin
install "plume-$target/plume" ~/.local/bin/
```

Or build it, with Rust 1.99 or later and a C compiler for the allocator:

```sh
cargo install --locked --git https://github.com/jarmatage/plume plume
```

plume is tested on Linux only.

- For VS Code, install [plume for Tcl](https://marketplace.visualstudio.com/items?itemName=jarmatage.plume-tcl), which brings its own `plume`.
- For Claude Code, install the [plume plugin](https://github.com/jarmatage/plume-agent-plugins), which shows Claude the findings while it edits Tcl.

## Usage

```sh
plume check             # lint the current directory
plume check --fix       # and apply the safe fixes
plume format            # format it in place
plume format --check    # only say what would change, for CI
plume server            # the language server, started by an editor
```

`plume check` prints each finding with its line:

```text
flow/place.tcl:42:20: warning: unknown-variable can't read "cels": no such variable; did you mean "cells"?
   |
42 | set count [llength $cels]
   |                    ^^^^^
Found 1 problem in 1 file.
```

Put a `plume.toml` at the root of your project to configure it:

```toml
line-length = 100
exclude = ["build/"]
mode = "standard"               # or "minimal", "strict"
extend-ignore = ["missing-dollar"]

[project]
signatures = ["sigs/eda.toml"]
```

To silence one finding, end its line with `;# noqa: rule-name`.

### In pre-commit

With `plume` installed:

```yaml
repos:
  - repo: local
    hooks:
      - id: plume-check
        name: plume check
        entry: plume check --force-exclude
        language: system
        files: \.(tcl|tm|sdc|upf)$
      - id: plume-format
        name: plume format
        entry: plume format --force-exclude
        language: system
        files: \.(tcl|tm|sdc|upf)$
```

## Documentation

- [The linter](docs/linter.md) and [its rules](docs/rules.md)
- [The formatter](docs/formatter.md)
- [The language server](docs/editor.md), and how to set up an editor
- [Configuration](docs/configuration.md)
- [Signature files](docs/signatures.md), for commands plume doesn't know
- [The workspace](docs/workspace.md): how plume finds files and packages

## Contributing

Bug reports are welcome, above all of findings on correct code: see
[CONTRIBUTING.md](CONTRIBUTING.md). Changes are listed in the
[changelog](CHANGELOG.md).

## License

MIT; see [LICENSE](LICENSE). The release archives also hold the licences of the
third-party code in the binary.
