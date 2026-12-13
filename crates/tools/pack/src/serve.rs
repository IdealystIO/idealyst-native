//! `--serve`: a static preview of a staged bundle. Not a production
//! server: one thread, no caching headers, no TLS.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tiny_http::{Header, Response, Server};

/// Serve `dir` at `addr` until the process is stopped. A path naming no
/// file gets `index.html`, so the app's client-side routes load. `gzip`:
/// the bundle was gzipped in place, so every response says so.
pub fn serve_dir(dir: &Path, addr: &str, gzip: bool) -> Result<()> {
    let server = Server::http(addr).map_err(|e| anyhow::anyhow!("listen on {addr}: {e}"))?;
    let root = std::fs::canonicalize(dir).with_context(|| format!("resolve {}", dir.display()))?;
    eprintln!("serving {} on http://{addr}", root.display());
    for request in server.incoming_requests() {
        let path = request.url().split(['?', '#']).next().unwrap_or("/").to_string();
        let file = resolve(&root, &path);
        let response = match file.and_then(|f| std::fs::read(&f).ok().map(|b| (f, b))) {
            Some((file, bytes)) => {
                let mut r = Response::from_data(bytes)
                    .with_header(header("Content-Type", content_type(&file)));
                if gzip {
                    r = r.with_header(header("Content-Encoding", "gzip"));
                }
                r
            }
            None => Response::from_data(b"not found".to_vec()).with_status_code(404),
        };
        let _ = request.respond(response);
    }
    Ok(())
}

/// The file `url_path` names under `root`: the file itself, else (for a
/// path that is not a file, e.g. a client-side route) `index.html`.
/// `None` for a path that leaves `root`.
pub(crate) fn resolve(root: &Path, url_path: &str) -> Option<PathBuf> {
    let rel = url_path.trim_start_matches('/');
    if !rel.is_empty() {
        if let Ok(file) = root.join(rel).canonicalize() {
            if !file.starts_with(root) {
                return None;
            }
            if file.is_file() {
                return Some(file);
            }
        }
        // A missing file with an extension is a missing asset, not a route.
        if Path::new(rel).extension().is_some() {
            return None;
        }
    }
    Some(root.join("index.html"))
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("a valid header")
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css; charset=utf-8",
        Some("json") | Some("webmanifest") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_resolve_and_client_routes_get_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("site");
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        std::fs::write(root.parent().unwrap().join("secret.txt"), "outside").unwrap();
        std::fs::write(root.join("index.html"), "page").unwrap();
        std::fs::write(root.join("pkg/app.js"), "js").unwrap();
        assert_eq!(resolve(&root, "/pkg/app.js"), Some(root.join("pkg/app.js")));
        assert_eq!(resolve(&root, "/"), Some(root.join("index.html")));
        assert_eq!(resolve(&root, "/settings/profile"), Some(root.join("index.html")));
        assert_eq!(resolve(&root, "/pkg/missing.js"), None, "a missing asset is a 404, not the page");
        assert_eq!(resolve(&root, "/../secret.txt"), None, "nothing outside the root");
    }
}
