#!/bin/sh
# Builds what a release holds for one target: target/dist/plume-TARGET.tar.gz,
# with the binary, the README, the licence and those of what is linked into
# the binary (see scripts/licences.py), and its .sha256.
#
#   sh scripts/dist.sh [TARGET]      (default: x86_64-unknown-linux-musl)
#
# The targets are musl ones: the binary is static, so it runs on hosts whose
# glibc is older than the one of the machine that built it. It needs
# `rustup target add TARGET`, musl-gcc (Debian and Ubuntu: musl-tools) and
# python3, and builds for the machine's own architecture only.
set -eu
cd "$(dirname "$0")/.."
target=${1:-x86_64-unknown-linux-musl}
build=${CARGO_TARGET_DIR:-target}
name=plume-$target
out=target/dist

rm -rf "${out:?}/$name"
mkdir -p "$out/$name"
# Before the build, which takes minutes: it fails if a licence isn't found.
python3 -I scripts/licences.py "$target" >"$out/$name/THIRD-PARTY-LICENSES.txt"

# mimalloc is C. The name of the variable is the target's, with `_` for `-`.
export "CC_$(echo "$target" | tr - _)=musl-gcc"
cargo build --profile shipped --locked --package plume --target "$target"
binary=$build/$target/shipped/plume

# A dynamic binary names its loader.
if readelf --program-headers --wide "$binary" | grep -q INTERP; then
    echo "dist: $binary is not static" >&2
    exit 1
fi

cp "$binary" README.md LICENSE "$out/$name/"
tar -C "$out" --owner=0 --group=0 --numeric-owner -czf "$out/$name.tar.gz" "$name"
rm -rf "${out:?}/$name"
(cd "$out" && sha256sum "$name.tar.gz" >"$name.tar.gz.sha256" && cat "$name.tar.gz.sha256")
