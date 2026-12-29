"""Wrap Idealyst's generated renderer in the local upload page, and point
the studio's page at its own directory (design-mcp serves it at /)."""
from pathlib import Path
import shutil
import sys

out = Path(sys.argv[1])
source = Path(__file__).parent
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
