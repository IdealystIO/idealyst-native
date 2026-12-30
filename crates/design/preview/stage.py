"""Wrap Idealyst's generated renderer in the local upload page, and point
the studio's page at its own directory (design-mcp serves it at /)."""
from pathlib import Path
import json
import shutil
import sys

out = Path(sys.argv[1])
source = Path(__file__).parent


def leb(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 127) << shift
        shift += 7
        if byte < 128:
            return value, at


def exports(data):
    """The names in a wasm module's export section."""
    at = 8
    while at < len(data):
        section = data[at]
        size, at = leb(data, at + 1)
        if section == 7:
            count, entry = leb(data, at)
            for _ in range(count):
                length, entry = leb(data, entry)
                yield data[entry:entry + length].decode()
                _, entry = leb(data, entry + length + 1)
        at += size


def check_previews():
    """Every component the vocabulary offers must have a preview in the
    renderer's wasm, or a design placing it draws a placeholder. rustc links
    only the crates something names, so a crate dropped from `web.rs` leaves
    the vocabulary (a native build) listing components the wasm lacks."""
    # A preview's table export is `__idealyst_table_preview__<hash>__<path>`.
    linked = set()
    for wasm in (out / "pkg").glob("*.wasm"):
        for name in exports(wasm.read_bytes()):
            if name.startswith("__idealyst_table_preview__"):
                linked.add(name.removeprefix("__idealyst_table_preview__").split("__", 1)[1])
    components = json.loads((out / "vocabulary.json").read_text())["components"]
    missing = [f'{c["module_path"]}::{c["name"]}' for c in components if f'{c["module_path"]}::{c["name"]}' not in linked]
    if missing:
        sys.exit("the renderer exports no preview for these vocabulary components (link their crate in web.rs):\n  " + "\n  ".join(missing))


check_previews()
index = out / "index.html"
html = index.read_text().replace('<base href="/"', '<base href="./"').replace('"/pkg/', '"./pkg/')
# Images load from the page's own server (the live preview serves the
# project's assets/ at /assets/), from data: and blob: URLs, and from any
# https:// address a design names (website builder D-11). Nothing else is
# fetched: no scripts, frames or connections beyond the page's own origin,
# and no plain-http images, however deeply a prop nests the URL. No
# 'unsafe-eval' either: page code goes in a file (frame.js), never through
# `Function` or `eval`.
policy = "default-src 'none'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; connect-src 'self'; style-src 'unsafe-inline' 'self'; img-src 'self' data: blob: https:; font-src 'self' data:"
guard = f'<meta http-equiv="Content-Security-Policy" content="{policy}">'
guard += """<script>
function report(message) {
  parent.design_ready(window, JSON.stringify({error:String(message)}), null)
}
// Browsers fire this when a resize outpaces a ResizeObserver callback. It
// says nothing about the design, so it must not raise the studio's banner.
// Matched by message, and only these two spellings, so real errors report.
const benign = /^ResizeObserver loop (completed with undelivered notifications|limit exceeded)/
window.addEventListener("error", e => { if (!benign.test(String(e.message))) report(e.message) })
window.addEventListener("unhandledrejection", e => report(e.reason))
</script>
<script src="./frame.js"></script>"""
(out / "render.html").write_text(html.replace("<head>", "<head>" + guard))
shutil.copyfile(source / "shell.html", index)
shutil.copyfile(source / "preview.js", out / "preview.js")
shutil.copyfile(source / "frame.js", out / "frame.js")

# design-mcp serves the studio's page at / (the live preview URL stays
# short); its scripts stay under studio/.
studio = out / "studio" / "index.html"
if studio.exists():
    page = studio.read_text().replace('<base href="/"', '<base href="/studio/"').replace('"/pkg/', '"/studio/pkg/')
    studio.write_text(page)
