//! Production SSR on axum (feature `axum`).
//!
//! [`router`] is an axum `Router` that serves a built web bundle's files
//! and server-renders every other GET path. It is meant as the fallback
//! of the server-function router, so one process answers page routes
//! with rendered HTML and `#[server]` routes with their results:
//!
//! ```ignore
//! let pages = backend_ssr::axum::router(config, my_app::register_scene_extensions, my_app::app);
//! let app = server::router().fallback_service(pages);
//! axum::serve(tokio::net::TcpListener::bind(addr).await?, app).await?;
//! ```
//!
//! Each render runs on a thread of its own, as [`newcore::serve`]'s do:
//! the renderer keeps per-render state in thread-locals (the initial path,
//! the viewport, the premint guard), which a pooled worker thread would
//! carry from one request into the next; and a render that panics is
//! answered with a 500 instead of taking a runtime worker down. The
//! request's task waits on the thread without blocking the runtime.
//!
//! [`newcore::serve`]: crate::newcore::serve

use std::path::PathBuf;
use std::sync::Arc;

use ::axum::body::Body;
use ::axum::http::{header, Method, Response, StatusCode, Uri};
use ::axum::Router;
use runtime_scene::{Element, Registry};

use crate::serve::{read_asset, DocumentParts};
use crate::{ServeConfig, SsrBackend};

/// What every request of one router shares.
struct Shared<A, R> {
    parts: DocumentParts,
    static_dir: Option<(PathBuf, PathBuf)>,
    register: R,
    app: A,
}

/// An axum `Router` serving `config.static_dir`'s files and rendering
/// every other GET (or HEAD) path with `app`, `register` being the scene
/// registry seam ([`newcore::render_path_with`]'s). Other methods get a
/// 405. See the module docs for composing it with `server::router()`.
///
/// [`newcore::render_path_with`]: crate::newcore::render_path_with
pub fn router<A, R>(config: ServeConfig, register: R, app: A) -> Router
where
    A: Fn() -> Element + Send + Sync + 'static,
    R: Fn(&mut Registry<SsrBackend>) + Send + Sync + 'static,
{
    let static_dir = config
        .static_dir
        .clone()
        .and_then(|dir| dir.canonicalize().ok().map(|canon| (dir, canon)));
    let shared = Arc::new(Shared { parts: DocumentParts::of(&config), static_dir, register, app });
    Router::new().fallback(move |method: Method, uri: Uri| {
        let shared = shared.clone();
        async move { respond(shared, method, uri).await }
    })
}

async fn respond<A, R>(shared: Arc<Shared<A, R>>, method: Method, uri: Uri) -> Response<Body>
where
    A: Fn() -> Element + Send + Sync + 'static,
    R: Fn(&mut Registry<SsrBackend>) + Send + Sync + 'static,
{
    if method != Method::GET && method != Method::HEAD {
        return status(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
    }
    let path = uri.path().to_string();
    if let Some((root, canon)) = &shared.static_dir {
        if let Some((bytes, content_type)) = read_asset(root, canon, &path) {
            return Response::builder()
                .header(header::CONTENT_TYPE, content_type)
                .body(Body::from(bytes))
                .expect("a static response builds");
        }
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let s = &*shared;
        let html = crate::newcore::render_page_document(&path, &s.parts, &s.register, &s.app);
        let _ = tx.send(html);
    });
    match rx.await {
        Ok(html) => Response::builder()
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .body(Body::from(html))
            .expect("a page response builds"),
        // The render thread panicked before it answered.
        Err(_) => status(
            StatusCode::INTERNAL_SERVER_ERROR,
            "<!DOCTYPE html><html><body><h1>500 — render panicked</h1></body></html>",
        ),
    }
}

fn status(code: StatusCode, body: &'static str) -> Response<Body> {
    Response::builder()
        .status(code)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(Body::from(body))
        .expect("a status response builds")
}
