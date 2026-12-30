//! The Theme tab, the token and theme pages (spec 3868 UI-10, UI-11) and the
//! Images panel (UI-12) in the mounted page.

use serde_json::{json, Value as Json};

use runtime_core::Color;

use super::*;
use crate::assets::Why;

const BRAND: &str = "design/themes/brand.theme.json";
const NIGHT: &str = "design/themes/night.theme.json";
const TOKENS: &str = "design/tokens.json";

fn resolved(missing: &[&str]) -> Json {
    let values = |surface: &str| {
        let mut v = json!({
            "color-surface": {"value": {"color": surface}},
            "color-muted": {"value": {"color": "#00000080"}, "derive": "mix(color-text, color-surface, 85%)"},
            "space-md": {"value": {"px": 12}},
            "radius-pill": {"value": {"px": 9999}},
            "type-line": {"value": {"number": 1.45}},
            "intent-info-bg": {"value": {"color": "#111111"}},
        });
        for name in missing {
            v.as_object_mut().unwrap().remove(*name);
        }
        v
    };
    json!({
        "default_mode": "system",
        "kinds": {"color-surface": "color", "color-muted": "color", "space-md": "length", "radius-pill": "length",
            "type-line": "number", "intent-info-bg": "color"},
        "groups": {"intent": {"members": ["info"], "tokens": ["bg"]}},
        "modes": [
            {"name": "light", "scheme": "light", "values": values("#FFFFFF")},
            {"name": "dark", "scheme": "dark", "values": values("#101010")},
        ],
    })
}

fn files() -> String {
    files_with(json!({"path": BRAND, "kind": "theme", "name": "brand", "default": true, "errors": 0, "resolved": resolved(&[])}))
}

fn files_with(brand: Json) -> String {
    let night = json!({"path": NIGHT, "kind": "theme", "name": "night", "errors": 0, "resolved": resolved(&["space-md"])});
    files_of(brand, night)
}

fn files_of(brand: Json, night: Json) -> String {
    let set = json!({"path": TOKENS, "kind": "tokens", "name": "AppTokens", "groups": [
        {"name": "space", "tokens": ["space-md"]},
        {"name": "radius", "tokens": ["radius-pill"]},
        {"name": "type", "tokens": ["type-line"]},
        {"name": "color", "tokens": ["color-surface", "color-muted"]},
    ]});
    format!("{set},{brand},{night}")
}

fn listed(s: Studio) {
    on_project(s, "models", &models(HELLO, &files(), ""));
}

/// The settings pane on its Theme tab, the picked theme `brand`.
fn tab(s: Studio) {
    let choice = |name: &str| ThemeChoice {
        name: name.into(),
        default_mode: "system".into(),
        modes: vec![("light".into(), Some("light".into())), ("dark".into(), Some("dark".into()))],
        // Fields the harness adds keep their defaults.
        ..ThemeChoice::default()
    };
    s.d3.design.set(Some(Design3 {
        kind: "screen".into(),
        themes: vec![choice("brand")],
        theme: Some("brand".into()),
        ..Design3::default()
    }));
    s.tab.set(crate::settings::THEME_TAB.to_string());
}

#[test]
fn the_theme_tab_lists_the_picked_themes_values_by_group() {
    let laid = lay_out_open(DESKTOP, FILE, listed, tab);
    for text in [
        "brand", "Follows the system", "Copy", "space", "radius", "type", "color · light · dark", "space-md", "12",
        "radius-pill", "full", "type-line", "1.45", "color-surface", "#FFFFFF", "mix(color-text, color-surface, 85%)",
        "Intent · 1 tone", "info", "1 token",
    ] {
        assert!(laid.text(text).is_some(), "{text:?} among {:?}", laid.all());
    }
    let (space, radius, color) = (laid.must_text("space"), laid.must_text("radius"), laid.must_text("color · light · dark"));
    assert!(space.y < radius.y && radius.y < color.y, "the token set's order, not the alphabet's");
}

#[test]
fn a_changed_value_says_what_it_was() {
    let laid = lay_out_open(DESKTOP, FILE, listed, |s| {
        tab(s);
        let changed = files().replace("#FFFFFF", "#3355FF");
        on_project(s, "models", &models(HELLO, &changed, ""));
    });
    assert!(laid.text("was #FFFFFF").is_some(), "{:?}", laid.all());
}

#[test]
fn a_theme_with_errors_keeps_its_last_good_values_under_an_alert() {
    let laid = lay_out_open(DESKTOP, FILE, listed, |s| {
        tab(s);
        let broken = json!({"path": BRAND, "kind": "theme", "name": "brand", "errors": 1, "problems": [
            {"severity": "error", "rule": "unknown-token", "file": BRAND, "message": "no such token"}]});
        on_project(s, "models", &models(HELLO, &files_with(broken), ""));
    });
    assert!(laid.text("Showing the last good save").is_some(), "{:?}", laid.all());
    assert!(laid.text("#FFFFFF").is_some(), "{:?}", laid.all());
}

#[test]
fn no_token_set_says_there_is_no_theme() {
    let laid = lay_out(DESKTOP, tab);
    laid.shown("No theme yet").expect("the tab");
}

#[test]
fn a_theme_page_has_the_default_tag_counts_cards_and_tones() {
    let laid = lay_out_open(DESKTOP, BRAND, listed, |_| {});
    for text in [
        "brand", "Default", "Light and dark, follows the system · 5 tokens, 1 tone", BRAND, "color", "color-surface",
        "#FFFFFF", "#101010", "space-md", "Intent · 1 tone", "Copy for your agent",
    ] {
        assert!(laid.text(text).is_some(), "{text:?} among {:?}", laid.all());
    }
}

#[test]
fn the_token_set_page_says_which_theme_lacks_a_value() {
    let laid = lay_out_open(DESKTOP, TOKENS, listed, |_| {});
    for text in ["AppTokens", "The names every theme gives a value to.", "space-md: Not set in night", "#FFFFFF"] {
        assert!(laid.text(text).is_some(), "{text:?} among {:?}", laid.all());
    }
}

/// Every node whose kind or style `wanted` accepts, in tree order.
fn nodes(laid: &Laid, node: u32, wanted: &dyn Fn(&str, Option<&StyleRules>) -> bool, out: &mut Vec<u32>) {
    if wanted(&laid.h.kind_of(node).unwrap_or_default(), laid.styles.get(&node)) {
        out.push(node);
    }
    for child in laid.h.children_of(node) {
        nodes(laid, child, wanted, out);
    }
}

fn matching(laid: &Laid, wanted: impl Fn(&str, Option<&StyleRules>) -> bool) -> Vec<u32> {
    let mut out = Vec::new();
    nodes(laid, laid.root, &wanted, &mut out);
    out
}

/// The nearest ancestor both nodes share: the row or card holding them.
fn holder(laid: &Laid, a: u32, b: u32) -> u32 {
    let up = |mut n: u32| {
        let mut all = vec![n];
        while let Some(p) = laid.parent.get(&n) {
            all.push(*p);
            n = *p;
        }
        all
    };
    let of_b = up(b);
    up(a).into_iter().find(|n| of_b.contains(n)).expect("one tree")
}

/// Whether `node` is drawn inside what holds it and the text `label`: it
/// starts there and its middle is there.
fn assert_inside_row(laid: &Laid, node: u32, label: &str) {
    let text = find(&laid.h, laid.root, label).unwrap_or_else(|| panic!("{label:?} among {:?}", laid.all()));
    let (row, f) = (laid.frames[&holder(laid, node, text)], laid.frames[&node]);
    assert!(f.width > 0.0 && f.height > 0.0, "{label}: no size {f:?}");
    assert!(
        f.x >= row.x && f.y >= row.y && f.x + f.width / 2.0 <= row.x + row.width && f.y + f.height / 2.0 <= row.y + row.height,
        "{label}: {f:?} outside its row {row:?}"
    );
}

/// 3868 review finding 2: the thumbnail's top layer is absolute and its
/// seat had no `position`, so in the browser every thumbnail stacked at the
/// window's top left, over the Files tab.
#[test]
fn regression_3868_2_a_thumbnail_lies_inside_its_row() {
    let laid = lay_out(DESKTOP, |s| images(s, 3));
    for name in ["img00.png", "img02.png"] {
        let thumb = matching(&laid, |kind, _| kind.starts_with(&format!("image \"/assets/{name}")));
        assert_eq!(thumb.len(), 1, "one thumbnail of {name}");
        assert_inside_row(&laid, thumb[0], name);
    }
}

/// 3868 review finding 3: the same for a colour with alpha, which drew over
/// the theme's title.
#[test]
fn regression_3868_3_an_alpha_swatch_lies_inside_its_row() {
    let page = lay_out_open(DESKTOP, BRAND, listed, |_| {});
    let tab = lay_out_open(DESKTOP, FILE, listed, tab);
    for (laid, swatches) in [(&page, 2), (&tab, 2)] {
        let paint = matching(laid, |_, style| {
            style.is_some_and(|r| r.background.as_ref().is_some_and(|b| *b == Tokenized::Literal(Color("#00000080".into()))))
        });
        assert_eq!(paint.len(), swatches, "one a mode");
        for node in paint {
            assert_inside_row(laid, node, "color-muted");
            let seat = laid.parent[&laid.parent[&node]];
            let under = matching(laid, |kind, _| kind.starts_with("image \"data:image/svg"));
            let checker = under.iter().find(|n| laid.parent.get(n) == Some(&seat)).expect("a checkerboard beside it");
            let (a, b) = (laid.frames[checker], laid.frames[&node]);
            assert_eq!((a.x, a.y, a.width, a.height), (b.x, b.y, b.width, b.height), "the colour covers it");
        }
    }
}

/// #4204: a two-mode card sized each swatch as its share of the card, so
/// with the borders of the row and the seats the swatches ran past the card,
/// which clipped the second one's right border.
#[test]
fn regression_4204_a_cards_swatches_fit_inside_it() {
    for window in [DESKTOP, PHONE] {
        let laid = lay_out_open(window, BRAND, listed, |_| {});
        // The two modes' blocks of `color-surface`, each in its seat.
        let seats: Vec<u32> = ["#FFFFFF", "#101010"]
            .into_iter()
            .map(|hex| {
                let painted = matching(&laid, |_, style| {
                    style.is_some_and(|r| {
                        r.height == Some(Tokenized::Literal(Length::Px(56.0)))
                            && r.background == Some(Tokenized::Literal(Color(hex.into())))
                    })
                });
                assert_eq!(painted.len(), 1, "one block of {hex} at {window:?}");
                laid.parent[&painted[0]]
            })
            .collect();
        let row = laid.frames[&holder(&laid, seats[0], seats[1])];
        let (first, second) = (laid.frames[&seats[0]], laid.frames[&seats[1]]);
        // Inside the row's own border.
        assert!(first.x >= row.x + 1.0 && first.x + first.width <= second.x + 0.01, "{window:?}: {first:?} {second:?} in {row:?}");
        assert!(second.x + second.width <= row.x + row.width - 1.0 + 0.01, "{window:?}: {second:?} past {row:?}");
        // Where the card is its full width, each block is whole in its seat.
        if window == DESKTOP {
            for seat in &seats {
                let (seat, block) = (laid.frames[seat], laid.frames[&laid.h.children_of(*seat)[0]]);
                assert!(block.x + block.width <= seat.x + seat.width - 1.0 + 0.01, "{block:?} clipped by {seat:?}");
            }
        }
    }
}

/// The corner samples' radius and whether the rounded box has its border.
fn corners(laid: &Laid) -> Vec<(f32, bool)> {
    matching(laid, |_, style| {
        style.is_some_and(|r| {
            r.width == Some(Tokenized::Literal(Length::Px(26.0))) && r.height == Some(Tokenized::Literal(Length::Px(18.0)))
        })
    })
    .into_iter()
    .map(|n| {
        let rules = &laid.styles[&n];
        let radius = match rules.border_top_left_radius {
            Some(Tokenized::Literal(Length::Px(r))) => r,
            ref other => panic!("no radius on the sample: {other:?}"),
        };
        (radius, rules.border_top_width.is_some())
    })
    .collect()
}

/// 3868 review finding 13: `{"full": true}` read `true` with no sample, and
/// the 4 and 8 px samples had their border on a square box around the
/// rounded one.
#[test]
fn regression_3868_13_a_radius_sample_is_round_and_full_reads_full() {
    for (value, radius) in [(r#"{"full":true}"#, 9.0), (r#"{"px":4}"#, 4.0)] {
        let listing = files().replace(r#"{"px":9999}"#, value);
        let laid = lay_out_open(DESKTOP, FILE, |s| on_project(s, "models", &models(HELLO, &listing, "")), tab);
        assert!(laid.text("true").is_none(), "{:?}", laid.all());
        assert_eq!(laid.text("full").is_some(), radius == 9.0, "{:?}", laid.all());
        assert_eq!(corners(&laid), [(radius, true)], "the rounded box is the bordered one");
    }
}

/// 3868 review finding 19: a bar, two swatches and no sample pushed each
/// row's name to a different place.
#[test]
fn regression_3868_19_token_names_line_up() {
    let laid = lay_out_open(DESKTOP, FILE, listed, tab);
    let x = |name: &str| laid.must_text(name).x;
    for name in ["radius-pill", "type-line", "color-surface"] {
        assert_eq!(x(name), x("space-md"), "{name}");
    }
}

fn broken_night() -> Json {
    json!({"path": NIGHT, "kind": "theme", "name": "night", "errors": 1, "resolved": resolved(&["space-md"]), "problems": [
        {"severity": "error", "rule": "missing-value", "file": NIGHT, "at": "night: modes.light",
         "message": "mode `light` has no value for `space-md`"}]})
}

fn good_brand() -> Json {
    json!({"path": BRAND, "kind": "theme", "name": "brand", "default": true, "errors": 0, "resolved": resolved(&[])})
}

/// 3868 review finding 8: a theme that lacks a value has `errors: 1`, so
/// its values were skipped and "Not set in {theme}" never showed.
#[test]
fn regression_3868_8_the_token_set_page_names_a_theme_with_errors() {
    let listing = files_of(good_brand(), broken_night());
    let laid = lay_out_open(DESKTOP, TOKENS, |s| on_project(s, "models", &models(HELLO, &listing, "")), |_| {});
    laid.shown("space-md: Not set in night").unwrap_or_else(|| panic!("{:?}", laid.all()));
}

/// The same when the default theme is the one lacking, on a fresh load: the
/// page listed the tokens with no values.
#[test]
fn regression_3868_8_a_fresh_load_of_a_broken_default_theme_keeps_the_values() {
    let mut brand = good_brand();
    brand["errors"] = json!(1);
    brand["resolved"] = resolved(&["space-md"]);
    let mut set_errors = broken_night();
    set_errors["errors"] = json!(0);
    let listing = files_of(brand, set_errors).replacen(r#""groups""#, r#""errors":1,"groups""#, 1);
    let laid = lay_out_open(DESKTOP, TOKENS, |s| on_project(s, "models", &models(HELLO, &listing, "")), |_| {});
    for text in ["#FFFFFF", "1.45", "AppTokens has errors", "space-md: Not set in brand"] {
        assert!(laid.shown(text).is_some(), "{text:?} among {:?}", laid.all());
    }
    assert!(laid.text("Showing the last good save").is_none(), "there is none");
}

/// 3868 review finding 14: the theme's errors ran together in one
/// paragraph, without places, a warning count or **Open**.
#[test]
fn regression_3868_14_the_theme_alert_lists_each_error_with_open() {
    let problem = |severity: &str, n: usize| {
        json!({"severity": severity, "rule": "r", "file": NIGHT, "at": format!("night: tokens.t{n}"), "message": format!("message {n}")})
    };
    let set_problems: Vec<Json> = (0..4).map(|n| problem("error", n)).chain([problem("warning", 9)]).collect();
    let listing = files().replacen(r#""groups""#, &format!(r#""errors":4,"problems":{},"groups""#, json!(set_problems)), 1);
    let laid = lay_out_open(DESKTOP, TOKENS, |s| on_project(s, "models", &models(HELLO, &listing, "")), |_| {});
    let mut last = 0.0;
    for n in 0..3 {
        let place = laid.shown(&format!("night › night: tokens.t{n}")).unwrap_or_else(|| panic!("{:?}", laid.all()));
        let message = laid.shown(&format!("message {n}")).expect("its message on its own line");
        assert!(place.y > last && message.y > place.y, "{place:?} {message:?}");
        last = message.y;
    }
    assert!(laid.text("message 3").is_none(), "three at most");
    laid.shown("and 1 more").expect("the rest");
    laid.shown("1 warning").expect("the warnings");
    let open = laid.shown("Open night").unwrap_or_else(|| panic!("{:?}", laid.all()));
    assert!(open.y > last, "under the errors: {open:?}");
}

fn assets_json(n: usize) -> String {
    let list: Vec<Json> = (0..n)
        .map(|i| {
            json!({"path": format!("/assets/img{i:02}.png"), "width": 4, "height": 4, "bytes": 10, "format": "png", "modified": i,
                "references": if i == 1 { json!([{"file": FILE, "node": "a"}]) } else if i == 2 {
                    json!([{"file": FILE, "node": "a"}, {"file": "design/other.screen.json", "node": "b"}])
                } else { json!([]) }})
        })
        .collect();
    json!({"assets": list}).to_string()
}

fn images(s: Studio, n: usize) {
    s.side.set(crate::files::IMAGES_SIDE.to_string());
    s.images.on_event(&assets_json(n));
}

#[test]
fn images_are_newest_first_with_who_uses_them() {
    let laid = lay_out(DESKTOP, |s| images(s, 3));
    let (newest, oldest) = (laid.must_text("img02.png"), laid.must_text("img00.png"));
    assert!(newest.y < oldest.y, "{newest:?} {oldest:?}");
    laid.must_text("Used by 2 designs");
    laid.must_text("Used by hello");
    laid.must_text("Not used yet");
    laid.must_text("4×4 · 10 B");
    laid.must_text("Copy for your agent");
    assert!(laid.text("Find an image").is_none());
}

/// 3868 review finding 19: beside the thumbnail, **Copy for your agent**
/// wrapped to two lines; it sits under the whole row.
#[test]
fn regression_3868_19_an_images_copy_button_has_the_rows_width() {
    let laid = lay_out(DESKTOP, |s| images(s, 1));
    let thumb = matching(&laid, |kind, _| kind.starts_with("image \"/assets/"));
    let (thumb, copy) = (laid.frames[&thumb[0]], laid.must_text("Copy for your agent"));
    assert!(copy.x < thumb.x + thumb.width && copy.y >= thumb.y + thumb.height, "{copy:?} {thumb:?}");
}

#[test]
fn an_empty_project_of_images_says_so() {
    let laid = lay_out(DESKTOP, |s| images(s, 0));
    laid.shown("No images yet").expect("empty");
    laid.shown("Add image").expect("the button");
    laid.shown("Drop images here").expect("the zone");
    let phone = lay_out(PHONE, |s| {
        s.toggle_files();
        images(s, 0)
    });
    assert!(phone.text("Drop images here").is_none(), "no dropping on a phone");
}

#[test]
fn over_twenty_images_offer_a_filter() {
    let laid = lay_out(DESKTOP, |s| {
        images(s, 21);
        s.images.filter.set("img00".into());
    });
    assert!(laid.text("img00.png").is_some() && laid.text("img20.png").is_none(), "{:?}", laid.all());
}

#[test]
fn an_upload_says_which_file_of_how_many() {
    let laid = lay_out(DESKTOP, |s| {
        images(s, 0);
        s.images.upload.set(crate::assets::Upload::Sending { name: "hero.jpg".into(), share: 0.5, at: 2, total: 3 });
    });
    laid.must_text("Adding hero.jpg · 2 of 3");
}

#[test]
fn each_refusal_reason_is_shown_for_its_file() {
    let reasons = [
        (Why::NotImage, "It isn't an image. Use png, jpg, webp, gif, svg, avif or ico."),
        (Why::TooLarge, "It's over 20 MB."),
        (Why::BadName, "Its name can't be used. Rename it and try again."),
        (Why::Stale, "This page is out of date. Reload it and try again."),
        (Why::NoAnswer, "The preview server didn't answer. Try again when it's back."),
    ];
    let laid = lay_out(DESKTOP, |s| {
        images(s, 0);
        for (i, (why, _)) in reasons.iter().enumerate() {
            s.images.refuse(format!("f{i}.txt"), why.clone());
        }
    });
    for (i, (_, text)) in reasons.iter().enumerate() {
        laid.must_text(&format!("f{i}.txt wasn't added"));
        laid.must_text(text);
    }
}
