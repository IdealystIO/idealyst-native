#!/bin/sh
# Run from the workspace root. The output is both the hosted site and the
# local asset directory installed under preview/<kit> beside design-mcp:
# the drop page (index.html), the renderer (render.html, pkg/), the kit
# vocabulary and the live preview's studio (studio/).
set -eu
app=crates/design/preview
kit=$(sed -n 's/^pub const KIT: &str = "\(.*\)";$/\1/p' crates/design/model/src/stock.rs)
[ -n "$kit" ] || { echo "no KIT in design-model's stock.rs" >&2; exit 1; }
out="${1:-$PWD/target/debug/preview/$kit}"
idealyst build --web "$app" --out-dir "$out"
# The live preview's studio (design-studio), served at / by design-mcp.
idealyst build --web crates/design/studio --out-dir "$out/studio"
cargo run --quiet -p design-preview > "$out/vocabulary.json"
# Also fails when the renderer lacks a preview the vocabulary lists.
python3 "$app/stage.py" "$out"
