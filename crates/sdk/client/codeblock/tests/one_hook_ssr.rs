//! An app with ONLY the one registration hook — no
//! `register_ssr_scene_handlers` — server-renders an SDK payload.
//!
//! The SSR/SSG wrapper calls the app's `register_scene_extensions` with
//! the `Registry<SsrBackend>` it renders through (`render_path_with` /
//! `render_all`). This is that call, with the hook written exactly as an
//! app writes it (bounds and names from `runtime_core` alone), so a code
//! block must come out as its real `<pre>` + per-token `<span>` DOM rather
//! than panicking for want of an SSR-specific hook.
#![cfg(not(target_arch = "wasm32"))]

use runtime_core::{AllCaps, Registry};
use runtime_shared::Color;
use runtime_vocabulary::glue::IntoElement;

/// The app's one hook, as an app writes it.
fn register_scene_extensions<H: AllCaps + 'static>(registry: &mut Registry<H>) {
    codeblock::register(registry);
}

#[test]
fn ssr_render_with_only_the_one_hook_renders_a_code_block() {
    let page = backend_ssr::newcore::render_path_with("/", register_scene_extensions, || {
        codeblock::code_block(vec![
            ("fn ".into(), Color("#888".into())),
            ("hello".into(), Color("#0a0".into())),
        ])
        .into_element()
    });
    assert!(page.html.contains("<pre"), "code block renders its <pre>: {}", page.html);
    assert!(page.html.contains("fn ") && page.html.contains("hello"), "tokens render: {}", page.html);
}

/// LumiTask #2869: a server-rendered code block scrolls a long line
/// sideways before hydration too, as the live web one does
/// (`tests/web_scroll.rs` measures it in a browser).
#[test]
fn regression_ssr_code_block_scrolls_long_lines() {
    let page = backend_ssr::newcore::render_path_with("/", register_scene_extensions, || {
        codeblock::code_block(vec![("cargo install idealyst --locked".into(), Color("#333".into()))]).into_element()
    });
    let pre = page.html.find("<pre").expect("a <pre>");
    let tag = &page.html[pre..pre + page.html[pre..].find('>').unwrap()];
    assert!(tag.contains("overflow-x") && tag.contains("auto"), "the <pre> scrolls sideways: {tag}");
}
