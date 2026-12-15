//! The static server `arena live` serves a built web app with.
//!
//! An app with routes (a navigator resolving `/projects/2` from the URL)
//! must load at a deep link, the way a real deployment and `idealyst dev`
//! serve it: a request for a path that is not a file and has no file
//! extension gets `index.html`, and the app's navigator takes it from
//! there. A missing asset (`/pkg/missing.js`, anything with an extension)
//! still answers 404, so a broken build is not hidden behind the shell.
//! This works because the built `index.html` imports `/pkg/…` by absolute
//! path, so it loads the same from any depth. Plain `python3 -m
//! http.server` answered 404 at every route but `/` (#3349).
//!
//! The server is Python's `http.server` with that one change; `python3` is
//! already in the arena runner image. It runs with `-I` (isolated: no
//! script directory or cwd on the import path), since `dist` is the agent's
//! output.

use std::path::Path;
use std::process::{Child, Command, Stdio};

/// The handler: `SimpleHTTPRequestHandler` with the index.html fallback
/// for extensionless routes. `argv`: port, bind address, root directory.
pub const SPA_SERVER_PY: &str = r##"
import http.server, os, sys

PORT, BIND, ROOT = int(sys.argv[1]), sys.argv[2], sys.argv[3]


class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **kw):
        super().__init__(*a, directory=ROOT, **kw)

    def send_head(self):
        path = self.translate_path(self.path)
        # Only routes fall back; a missing asset (has an extension) stays 404.
        route = self.path.split("?", 1)[0].split("#", 1)[0].rsplit("/", 1)[-1]
        if not os.path.exists(path) and "." not in route:
            self.path = "/index.html"
        return super().send_head()

    def log_message(self, *a):
        pass


http.server.ThreadingHTTPServer((BIND, PORT), Handler).serve_forever()
"##;

/// Serve `dist` on `bind:port` until the child is killed.
pub fn spawn(dist: &Path, bind: &str, port: u16) -> anyhow::Result<Child> {
    Command::new("python3")
        .arg("-I")
        .arg("-c")
        .arg(SPA_SERVER_PY)
        .arg(port.to_string())
        .arg(bind)
        .arg(dist)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| anyhow::anyhow!("starting the python3 static server: {e}"))
}
