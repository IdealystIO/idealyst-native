//! CLI — the `idealyst` command-line tool.

use runtime_core::{ui, Element};
use idea_ui::{Typography, Card};

use crate::shell::{
    CodeBlock, PageBody, PageHeader, Section, SectionWithCode, CodeBlockProps, PageTypographyProps,
    PageHeaderProps, SectionProps, SectionWithCodeProps,
};

pub fn page() -> Element {
    ui! {
        PageBody {
            PageHeader(
                title = "CLI".to_string(),
                description = "The `idealyst` binary orchestrates scaffolding, dev, build, and deploy.".to_string(),
            )

            Section(
                title = "Install".to_string(),
                body = "Install the CLI from the framework's registry with `cargo install \
                        idealyst-cli --index sparse+https://crates.idealyst.io/index/ --locked`. \
                        The installed binary is self-contained — it doesn't need the repo to \
                        keep working. `idealyst update` replaces it with the newest \
                        release.".to_string(),
            )

            SectionWithCode(
                title = "Scaffold".to_string(),
                body = "Create a new project, or initialize Idealyst inside an existing \
                        directory. `init` leaves unrelated files alone. If any file it \
                        would write already exists (`Cargo.toml`, `src/main.rs`, \
                        `.mcp.json`, ...) it writes nothing and lists them; `--force` \
                        replaces them.".to_string(),
                code = "idealyst new my-app          # fresh directory\n\
                        idealyst init                # existing directory".to_string(),
            )

            SectionWithCode(
                title = "Dev server".to_string(),
                body = "`dev` builds and runs the app on each platform (`--runtime-server` \
                        runs it in one sidecar process instead and connects each platform to \
                        it as a thin client over a WebSocket). Saves that change only literals \
                        or function bodies apply in place with signal values kept; a shape \
                        change rebuilds and restarts the app.".to_string(),
                code = "idealyst dev\n\
                        idealyst dev --web --runtime-server".to_string(),
            )

            SectionWithCode(
                title = "Build".to_string(),
                body = "Build production artifacts for one or more platforms. Pass `--release` \
                        for a release profile; pass per-target boolean flags (`--web`, `--ios`, \
                        `--android`, `--macos`, `--roku`) to pick targets. `--android` \
                        writes a signed APK to `dist/android/<name>-<version>.apk`, signed \
                        with the keystore in `[package.metadata.idealyst.app.android.signing]` \
                        (the debug keystore when unset).".to_string(),
                code = "idealyst build --release --web\n\
                        idealyst build --release --ios\n\
                        idealyst build --release --android".to_string(),
            )

            SectionWithCode(
                title = "Build-time CSS (web)".to_string(),
                body = "`--premint` extracts static styles into a content-addressed CSS \
                        asset at build time; anything it can't enumerate falls back to \
                        the runtime style engine, so it is always safe. \
                        `--premint-report` builds the same bundle and logs one console \
                        warning per style that still reaches the engine, with its \
                        source line — drive that list to zero, then ship \
                        `--premint-only`, which compiles the style engine out of the \
                        wasm entirely. Web-only; native targets always keep the full \
                        engine and render identically. The same three flags work on \
                        `idealyst dev --web` (local mode): the dev loop rebuilds the CSS \
                        asset on every save and serves the real premint bundle, so \
                        the guard warnings (and `--premint-only` panics) surface \
                        while you iterate instead of after a deploy.".to_string(),
                code = "idealyst build --release --web --premint-report\n\
                        idealyst build --release --web --premint-only\n\
                        idealyst dev --web --premint".to_string(),
            )

            SectionWithCode(
                title = "Run".to_string(),
                body = "Build and launch on a connected device or simulator. The target \
                        platform is a positional argument. On iOS, `--simulator` picks the \
                        simulator by name or UDID (`run ios` and `dev --ios`; `run ios \
                        --udid` works too); without it the first booted simulator is used. \
                        The chosen simulator is printed before the build, and if others are \
                        booted they are listed so you can pick one. `--device` builds, signs, \
                        and installs on a connected iPhone or iPad, and `--udid` picks which \
                        one. The app is never started under a debugger: on iOS 17 and later \
                        it is launched with `xcrun devicectl`; on older versions there is no \
                        way to launch it from the Mac without one, so the run installs it and \
                        tells you to open it on the device. If the device hasn't trusted your \
                        developer certificate, the launch fails with a pointer to Settings \
                        \u{2192} General \u{2192} VPN & Device Management.".to_string(),
                code = "idealyst run ios\n\
                        idealyst run ios --simulator \"iPad Pro 13-inch (M4)\"\n\
                        idealyst dev --ios --simulator 471A6C9B-9AA6-4134-8EE7-5E5466CF8F55\n\
                        idealyst run ios --device\n\
                        idealyst run ios --device --udid 00008030-001A2B3C4D5E802E\n\
                        idealyst run android".to_string(),
            )

            Card {
                Typography(content = "Other commands".to_string(), kind = idea_ui::typography_kind::H2)
                Typography(
                    content = "`check` runs `cargo check` across configured platforms. `clean` \
                               removes the build output the CLI owns (the web, dev-server and MCP \
                               target dirs, and the copies an isolated session keeps under \
                               `target/isolated/`); `clean --stale` keeps what current builds \
                               use and drops only superseded output. Across every project on \
                               the machine, `clean --builds` lists each target dir the CLI has \
                               built into, and `clean --older-than <DAYS>` / `clean --budget \
                               <GB>` remove the least recently used of them. A target dir no \
                               build has used for 30 days is removed automatically; \
                               `IDEALYST_BUILD_DIR_TTL_DAYS` changes that (`0` turns it off) and \
                               `IDEALYST_BUILD_BUDGET_GB` adds a size budget. `sync` regenerates derived assets \
                               (icons, splash screens) from the project config. `doctor` checks \
                               your toolchain per target. `brs` collects and emits BrightScript \
                               methods for the Roku backend. `android provisioning-qr` prints the QR \
                               code that makes a device-owner app (the `device-admin` SDK) the \
                               owner of a freshly reset device. `scaffold <platform>` is reserved \
                               for exporting a generated wrapper project into the repo; it is \
                               not implemented yet and only prints a notice.".to_string(),
                    muted = true,
                )
                CodeBlock(
                    code = "idealyst check\n\
                            idealyst clean --stale\n\
                            idealyst clean --builds\n\
                            idealyst clean --budget 40 --dry-run\n\
                            idealyst sync\n\
                            idealyst doctor\n\
                            idealyst brs\n\
                            idealyst android provisioning-qr --download-url https://example.com/agent.apk".to_string(),
                )
            }
        }
    }
}
