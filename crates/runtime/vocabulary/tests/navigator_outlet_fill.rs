//! Which default an unstyled navigator outlet takes, by placement.
//!
//! An outlet that fills a bounded parent keeps `outlet_fill_rules`
//! (`flex: 1 1 0`, `min-height: 0`). An outlet in scroll content (a
//! vertical scroller, a footer after it) takes
//! `outlet_scroll_content_rules` (`flex: 1 0 auto`), and its screens'
//! flow fill follows. An author style on the outlet always wins. What
//! each default lays out to is pinned per layout engine: taffy in
//! `runtime-layout`'s `navigator_outlet_placements`, SSR CSS in
//! `backend-ssr`'s `navigator_outlet_fill`, the browser in
//! `backend-web`'s `navigator_outlet_fill_tests`.

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::primitives::navigator::{
    outlet_fill_rules, outlet_scroll_content_rules, screen_flow_fill_rules, screen_scroll_content_rules, Route,
};
use runtime_shared::primitives::scroll_view::ScrollAxis;
use runtime_shared::{Length, StyleRules};
use runtime_vocabulary::builders::{navigator_outlet, scroll_view, stack_navigator, swap_navigator, text, view};

const HOME: Route<()> = Route::new("home", "/");

/// The sizing fields the two defaults differ on.
fn digest(r: &StyleRules) -> String {
    format!(
        "shrink={:?} basis={:?} min_h={:?} grow={:?}",
        r.flex_shrink, r.flex_basis, r.min_height, r.flex_grow
    )
}

fn harness() -> Harness {
    let h = Harness::new();
    h.record_all();
    h.set_style_line(|node, style| format!("apply_style n{node} {}", digest(style)));
    h
}

/// The style lines applied to every `mark_container` node (navigator
/// outlets), in mount order.
fn outlet_styles(h: &Harness) -> Vec<String> {
    let log = h.take_log();
    let outlets: Vec<String> = log
        .iter()
        .filter_map(|l| l.strip_prefix("mark_container ").map(|n| format!("apply_style {n} ")))
        .collect();
    outlets
        .iter()
        .map(|prefix| {
            log.iter()
                .rev()
                .find(|l| l.starts_with(prefix.as_str()))
                .map(|l| l[prefix.len()..].to_string())
                .unwrap_or_else(|| panic!("no style applied to {prefix}: {log:?}"))
        })
        .collect()
}

fn page() -> runtime_scene::Element {
    view().child(text().content("page")).build()
}

/// A swap navigator whose layout puts `outlet` where `wrap` says.
fn swap_with(wrap: impl Fn(runtime_scene::Element) -> runtime_scene::Element + 'static) -> runtime_scene::Element {
    swap_navigator(&HOME)
        .screen(HOME, |_| page())
        .layout(move || wrap(navigator_outlet().build()))
        .build()
}

fn footer() -> runtime_scene::Element {
    view().child(text().content("footer")).build()
}

#[test]
fn a_bounded_outlet_keeps_the_fill_default() {
    let h = harness();
    h.world.clone().enter(|| {
        let _r = realize(
            &h.backend,
            &h.registry,
            swap_with(|outlet| view().child(text().content("header")).child(outlet).build()),
        );
        assert_eq!(outlet_styles(&h), vec![digest(&outlet_fill_rules())]);
    });
}

/// REGRESSION (#3855): an outlet in a page scroller, with a footer after
/// it, got the bounded fill (`flex: 1 1 0`, `min-height: 0`) and collapsed,
/// so the footer drew over the screen. It takes the scroll-content default.
#[test]
fn regression_outlet_in_a_scroll_view_collapsed_to_zero_height() {
    let h = harness();
    h.world.clone().enter(|| {
        let _r = realize(
            &h.backend,
            &h.registry,
            swap_with(|outlet| scroll_view().child(outlet).child(footer()).build()),
        );
        assert_eq!(outlet_styles(&h), vec![digest(&outlet_scroll_content_rules())]);
    });
}

/// The navigator itself inside the scroller (the layout around it), not
/// only an outlet placed straight in it.
#[test]
fn a_navigator_inside_a_scroll_view_gives_its_outlet_the_scroll_content_default() {
    let h = harness();
    h.world.clone().enter(|| {
        let nav = swap_with(|outlet| view().child(outlet).build());
        let _r = realize(&h.backend, &h.registry, scroll_view().child(nav).child(footer()).build());
        assert_eq!(outlet_styles(&h), vec![digest(&outlet_scroll_content_rules())]);
    });
}

#[test]
fn a_horizontal_scroller_is_not_scroll_content_for_the_outlet() {
    let h = harness();
    h.world.clone().enter(|| {
        let _r = realize(
            &h.backend,
            &h.registry,
            swap_with(|outlet| scroll_view().axis(ScrollAxis::Horizontal).child(outlet).build()),
        );
        assert_eq!(outlet_styles(&h), vec![digest(&outlet_fill_rules())]);
    });
}

/// The false positive: scroller → fixed-height box → outlet still reads as
/// scroll content. The author's style on the outlet replaces the default,
/// and the outlet's screens get the bounded flow fill.
#[test]
fn an_author_style_on_the_outlet_beats_the_scroll_content_default() {
    let h = harness();
    h.world.clone().enter(|| {
        let element = stack_navigator(&HOME)
            .screen(HOME, |_| page())
            .layout(|| {
                let fixed = StyleRules { height: Some(Length::Px(300.0).into()), ..Default::default() };
                scroll_view()
                    .child(view().style(fixed).child(navigator_outlet().style(outlet_fill_rules()).build()).build())
                    .build()
            })
            .build();
        let _r = realize(&h.backend, &h.registry, element);
        let log = h.ops();
        assert_eq!(outlet_styles(&h), vec![digest(&outlet_fill_rules())], "the author's style is applied");
        let flow = format!(" {}", digest(&screen_flow_fill_rules()));
        assert!(
            log.iter().any(|l| l.starts_with("apply_style") && l.ends_with(&flow)),
            "the screen gets the bounded flow fill: {log:?}"
        );
    });
}

/// A stack's screens grow with their content in an outlet that does.
#[test]
fn stack_screens_in_scroll_content_grow_with_their_content() {
    let h = harness();
    h.world.clone().enter(|| {
        let element = stack_navigator(&HOME)
            .screen(HOME, |_| page())
            .layout(|| scroll_view().child(navigator_outlet().build()).child(footer()).build())
            .build();
        let _r = realize(&h.backend, &h.registry, element);
        let log = h.ops();
        let grows = format!(" {}", digest(&screen_scroll_content_rules()));
        assert!(
            log.iter().any(|l| l.starts_with("apply_style") && l.ends_with(&grows)),
            "the screen takes the scroll-content flow fill: {log:?}"
        );
        assert_eq!(outlet_styles(&h), vec![digest(&outlet_scroll_content_rules())]);
    });
}

/// A navigator nested in a screen follows its parent's outlet: in an
/// outlet that grows with its screen, the nested outlet does too; in a
/// bounded outlet (an author style), it fills, even with a page scroller
/// further out.
#[test]
fn a_nested_navigator_follows_its_parent_outlet() {
    let nested = || swap_with(|outlet| view().child(outlet).build());
    for (author_styled, want) in [(false, outlet_scroll_content_rules()), (true, outlet_fill_rules())] {
        let h = harness();
        h.world.clone().enter(|| {
            let element = swap_navigator(&HOME)
                .screen(HOME, move |_| view().child(nested()).build())
                .layout(move || {
                    let outlet = if author_styled {
                        navigator_outlet().style(outlet_fill_rules()).build()
                    } else {
                        navigator_outlet().build()
                    };
                    scroll_view().child(outlet).child(footer()).build()
                })
                .build();
            let _r = realize(&h.backend, &h.registry, element);
            let seen = outlet_styles(&h);
            assert_eq!(seen.len(), 2, "two outlets: {seen:?}");
            assert_eq!(seen[1], digest(&want), "author_styled={author_styled}: the nested outlet");
        });
    }
}
