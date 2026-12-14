//! `minio` — an S3-compatible object store. No variants. Exposes the
//! endpoint + credentials to the app as `MINIO_*`.
//!
//! The store is RustFS (`rustfs/rustfs`), under the `minio` id, service
//! name and env so `--minio` and the apps that read `MINIO_*` stay as they
//! are. Not `minio/minio`: that image (and `minio/mc`) left Docker Hub in
//! 2026-09, so a machine without it cached cannot pull it. RustFS does not
//! read MinIO's on-disk format, so its data lives in its own volume.
//! Pinned, not `latest`: a store's on-disk format and admin API are what
//! an upgrade breaks.

use crate::devcontainer::service::{Ctx, DevService, ServiceFragment};

pub struct Minio;

impl DevService for Minio {
    fn id(&self) -> &'static str {
        "minio"
    }
    fn label(&self) -> &'static str {
        "S3 store (RustFS)"
    }
    fn description(&self) -> &'static str {
        "S3-compatible object storage (RustFS) — exposes MINIO_ENDPOINT + credentials"
    }

    fn fragment(&self, _variant: Option<&str>, _ctx: &Ctx) -> ServiceFragment {
        ServiceFragment {
            // RustFS serves the S3 API on 9000 and, with the console
            // enabled, the web console on 9001 (`/rustfs/console/`). Both stay
            // on the compose network; no host ports are published (the dev
            // container reaches it by service name), keeping the sidecar
            // side-effect-free on the host. It needs no `command`.
            service: Some(
                serde_yaml::from_str(
                    r#"
image: rustfs/rustfs:1.0.7
restart: unless-stopped
environment:
  RUSTFS_ACCESS_KEY: minioadmin
  RUSTFS_SECRET_KEY: minioadmin
  RUSTFS_CONSOLE_ENABLE: "true"
volumes:
  - idealyst-rustfs-data:/data
healthcheck:
  test: ["CMD", "curl", "-fsS", "http://localhost:9000/health/ready"]
  interval: 5s
  timeout: 3s
  retries: 12
"#,
                )
                .expect("valid minio service yaml"),
            ),
            app_env: vec![
                ("MINIO_ENDPOINT".into(), "http://minio:9000".into()),
                ("MINIO_ACCESS_KEY".into(), "minioadmin".into()),
                ("MINIO_SECRET_KEY".into(), "minioadmin".into()),
            ],
            volumes: vec!["idealyst-rustfs-data".into()],
            ..Default::default()
        }
    }
}
