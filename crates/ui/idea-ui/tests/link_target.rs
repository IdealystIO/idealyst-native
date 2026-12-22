//! #3863: where a link opens on web. `mailto:` / `tel:` / `sms:` links
//! opened an empty new tab that stayed behind once the mail or phone app
//! took over, and an app had no way to keep an `https` link (a PDF, a
//! sister site) in the same tab. The resolved choice reaches the backend
//! as `LinkConfig::new_tab`, which the web link and SSR turn into
//! `target="_blank"`.

use idea_ui::{install_idea_theme, light_theme, Link};
use runtime_core::{text, ui, LinkTarget};

fn new_tabs(build: impl FnOnce() -> runtime_core::Element) -> Vec<bool> {
    let h = host_mock::Harness::new();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    let realized = h.mount(tree);
    h.flush();
    let out = h.shared.link_new_tabs.borrow().clone();
    drop(realized);
    out
}

#[test]
fn regression_mailto_and_tel_links_opened_a_blank_new_tab() {
    let tabs = new_tabs(|| {
        ui! {
            view {
                Link(label = "Docs", url = "https://example.com/docs")
                Link(label = "Write", url = "mailto:info@example.com")
                Link(label = "Call", url = "tel:+15551234567")
                Link(label = "Text", url = "sms:+15551234567")
            }
        }
    });
    assert_eq!(tabs, vec![true, false, false, false]);
}

#[test]
fn link_target_overrides_the_default_on_component_and_primitive() {
    let tabs = new_tabs(|| {
        ui! {
            view {
                Link(label = "Brochure", url = "https://example.com/a.pdf", target = LinkTarget::SameWindow)
                Link(label = "Write", url = "mailto:info@example.com", target = LinkTarget::NewTab)
                link(external = "https://sister.example", target = LinkTarget::SameWindow) { text("Sister") }
                link(external = "https://example.com") { text("Default") }
            }
        }
    });
    assert_eq!(tabs, vec![false, true, false, true]);
}
