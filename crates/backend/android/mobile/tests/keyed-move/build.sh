#!/usr/bin/env bash
# Run with the workspace idealyst CLI built in target/debug.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../../../.." && pwd)"
out="$repo/target/keyed-move-probe"
mkdir -p "$out/app"
cp -R "$here/src" "$out/app/"
sed "s|path = \"../../../../../|path = \"$repo/crates/|" "$here/Cargo.toml" >"$out/app/Cargo.toml"
cd "$out/app"
CARGO_TARGET_DIR="$out/cargo" "$repo/target/debug/idealyst" build --android
