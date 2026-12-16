#!/bin/sh
# Run from the workspace root. The output is both the hosted site and the
# local asset directory installed under preview/<kit> beside design-mcp.
set -eu
app=crates/design/preview
out="${1:-$PWD/target/debug/preview/32.0.0}"
idealyst build --web "$app" --out-dir "$out"
python3 "$app/stage.py" "$out"
cargo run --quiet -p design-preview > "$out/vocabulary.json"
