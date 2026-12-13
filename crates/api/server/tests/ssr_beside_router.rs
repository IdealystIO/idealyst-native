//! Production SSR and server functions in one process: backend-ssr's
//! axum adapter as the fallback of `server::router()`.
//!
//! Server mode only (`cargo test -p server --features server`): a
//! `#[server]` function has its real body, and the router answers it.

#[cfg(feature = "server")]
mod server_side {
    use std::net::SocketAddr;

    use backend_ssr::ServeConfig;
    use runtime_vocabulary::builders::{text, view};
    use server::{server, ServerError};
    use tokio::net::TcpListener;

    #[server]
    pub async fn add(a: i32, b: i32) -> Result<i32, ServerError> {
        Ok(a + b)
    }

    fn app() -> runtime_core::Element {
        view().child(text().content("hello from the server")).build()
    }

    async fn boot(static_dir: std::path::PathBuf) -> SocketAddr {
        let pages = backend_ssr::axum::router(
            ServeConfig {
                bundle_module: Some("/pkg/app.js".into()),
                static_dir: Some(static_dir),
                extra_head: None,
                premint_css: None,
            },
            |_registry| {},
            app,
        );
        let app = server::router().fallback_service(pages);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        addr
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_axum_app_serves_rendered_pages_static_files_and_server_functions() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("pkg")).unwrap();
        std::fs::write(dir.path().join("pkg/app.js"), "export default function init() {}").unwrap();
        let addr = boot(dir.path().to_path_buf()).await;
        let client = net::Client::new();

        // A page route: the server-rendered document, booting the bundle.
        let page = client.get(format!("http://{addr}/about")).send().await.unwrap();
        assert_eq!(page.status(), 200);
        assert!(page.header("content-type").unwrap().starts_with("text/html"));
        let html = page.text().await.unwrap();
        assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
        assert!(html.contains("hello from the server"), "the page is rendered: {html}");
        assert!(html.contains("/pkg/app.js"), "the page boots the bundle: {html}");

        // A file of the bundle.
        let js = client.get(format!("http://{addr}/pkg/app.js")).send().await.unwrap();
        assert_eq!(js.status(), 200);
        assert!(js.header("content-type").unwrap().starts_with("text/javascript"));
        assert_eq!(js.text().await.unwrap(), "export default function init() {}");

        // A server function, in the same process.
        let sum = client
            .post(format!("http://{addr}/_srv/add"))
            .body(net::Json(&(2i32, 3i32)))
            .send()
            .await
            .unwrap();
        let result: Result<i32, ServerError> = sum.json().await.unwrap();
        assert_eq!(result, Ok(5));

        // Pages answer GET and HEAD only.
        let post = client.post(format!("http://{addr}/about")).send().await.unwrap();
        assert_eq!(post.status(), 405);
    }

    /// A render that panics answers 500, and the server keeps serving.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_render_that_panics_answers_500_and_the_server_carries_on() {
        let pages = backend_ssr::axum::router(
            ServeConfig { bundle_module: None, static_dir: None, extra_head: None, premint_css: None },
            |_registry| {},
            || panic!("the page failed to build"),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, server::router().fallback_service(pages)).await;
        });
        let client = net::Client::new();
        for _ in 0..2 {
            let r = client.get(format!("http://{addr}/")).send().await.unwrap();
            assert_eq!(r.status(), 500);
        }
        let sum = client
            .post(format!("http://{addr}/_srv/add"))
            .body(net::Json(&(1i32, 1i32)))
            .send()
            .await
            .unwrap();
        let result: Result<i32, ServerError> = sum.json().await.unwrap();
        assert_eq!(result, Ok(2));
    }
}
