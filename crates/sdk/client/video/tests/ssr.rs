//! The server renders a `Video` as the `<video>` element its web leg
//! adopts on hydration (#3850), on any OS: `register` gives a `Document`
//! host the server handler before any native leg, so a macOS SSG build
//! does not fall through to the placeholder `<div>`.

#![cfg(not(target_arch = "wasm32"))]

use runtime_vocabulary::builders::{text, view};
use runtime_vocabulary::glue::IntoElement;
use video::prelude::*;
use video::ObjectFit;

#[test]
fn ssr_renders_the_video_element_the_web_leg_adopts() {
    let html = backend_ssr::newcore::render_path_with(
        "/",
        video::register,
        || {
            view()
                .child(
                    Video(VideoProps {
                        source: url("/hero.mp4"),
                        autoplay: true,
                        loop_playback: true,
                        object_fit: ObjectFit::Cover,
                        ..Default::default()
                    })
                    .into_element(),
                )
                .child(text().content("Moran Group").build())
                .build()
        },
    )
    .html;
    let video = html.split("<video").nth(1).and_then(|rest| rest.split('>').next()).unwrap_or_else(|| panic!("a <video>: {html}"));
    for attr in [r#"src="/hero.mp4""#, "autoplay", "muted", "loop", "playsinline", r#"data-external-kind="video::VideoProps""#, "object-fit:cover"] {
        assert!(video.contains(attr), "`{attr}` on the server <video>: {html}");
    }
    assert!(!video.contains("controls"), "{html}");
    assert!(html.contains("</video><span>Moran Group</span>"), "the sibling follows the video: {html}");
}
