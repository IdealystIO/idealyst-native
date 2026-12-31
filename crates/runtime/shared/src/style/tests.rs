use super::*;

// --- Interaction properties: cursor + user_select -----------------------

// The framework imposes no cursor/selection default: a fresh StyleRules
// leaves both unset, so a bare primitive inherits the platform default and
// only an author/component opt-in produces a non-default value.
#[test]
fn cursor_and_user_select_default_to_unset() {
    let r = StyleRules::default();
    assert_eq!(r.cursor, None);
    assert_eq!(r.user_select, None);
}

// `merge` overlays cursor/user_select like any other property: a set value
// in `other` wins, an unset value leaves the base untouched.
#[test]
fn merge_overlays_cursor_and_user_select() {
    let base = StyleRules {
        cursor: Some(Cursor::Pointer),
        user_select: Some(UserSelect::None),
        ..Default::default()
    };
    // An overlay that sets neither leaves the base values intact.
    let unchanged = base.clone().merge(&StyleRules::default());
    assert_eq!(unchanged.cursor, Some(Cursor::Pointer));
    assert_eq!(unchanged.user_select, Some(UserSelect::None));
    // An overlay that sets them wins.
    let over = StyleRules {
        cursor: Some(Cursor::Text),
        user_select: Some(UserSelect::Text),
        ..Default::default()
    };
    let merged = base.merge(&over);
    assert_eq!(merged.cursor, Some(Cursor::Text));
    assert_eq!(merged.user_select, Some(UserSelect::Text));
}

// Distinct cursor / user_select values must produce distinct content keys
// (else the backend's class cache would collide a pointer button with a
// text one and mint a single shared class). Equal values share a key.
#[test]
fn content_key_distinguishes_cursor_and_user_select() {
    let pointer = StyleRules { cursor: Some(Cursor::Pointer), ..Default::default() };
    let text = StyleRules { cursor: Some(Cursor::Text), ..Default::default() };
    let none = StyleRules::default();
    assert_ne!(pointer.content_key(), text.content_key());
    assert_ne!(pointer.content_key(), none.content_key());
    assert_eq!(pointer.content_key(), pointer.clone().content_key());

    let no_sel = StyleRules { user_select: Some(UserSelect::None), ..Default::default() };
    let all_sel = StyleRules { user_select: Some(UserSelect::All), ..Default::default() };
    assert_ne!(no_sel.content_key(), all_sel.content_key());
    assert_ne!(no_sel.content_key(), none.content_key());
}

// ----- border_style: merge + content_key ---------------------------------

// `border_style` overlays like any other property, and an overlay that
// only changes a WIDTH (a hover/focus state thickening the edge) must
// keep the base's pattern rather than silently reverting to solid.
#[test]
fn merge_keeps_border_style_under_a_width_only_overlay() {
    let base = StyleRules {
        border_style: Some(BorderStyle::Dashed),
        border_top_width: Some(Tokenized::Literal(1.0)),
        ..Default::default()
    };
    let hover = StyleRules { border_top_width: Some(Tokenized::Literal(2.0)), ..Default::default() };
    assert_eq!(base.clone().merge(&hover).border_style, Some(BorderStyle::Dashed));
    let dotted = StyleRules { border_style: Some(BorderStyle::Dotted), ..Default::default() };
    assert_eq!(base.merge(&dotted).border_style, Some(BorderStyle::Dotted));
}

// A dashed and a solid border with the same width/colour must mint
// different classes on web — a shared class would draw one of them wrong.
#[test]
fn max_lines_merges_and_keys() {
    let base = StyleRules { max_lines: Some(1), ..Default::default() };
    let hover = StyleRules { color: Some(Tokenized::Literal(Color("#fff".into()))), ..Default::default() };
    assert_eq!(base.clone().merge(&hover).max_lines, Some(1), "an overlay without it keeps it");
    let two = StyleRules { max_lines: Some(2), ..Default::default() };
    assert_eq!(base.clone().merge(&two).max_lines, Some(2));
    let none = StyleRules::default();
    assert_ne!(base.content_key(), two.content_key());
    assert_ne!(base.content_key(), none.content_key());
}

#[test]
fn z_index_merges_and_keys() {
    let base = StyleRules { z_index: Some(2), ..Default::default() };
    let hover = StyleRules { color: Some(Tokenized::Literal(Color("#fff".into()))), ..Default::default() };
    assert_eq!(base.clone().merge(&hover).z_index, Some(2), "an overlay without it keeps it");
    let five = StyleRules { z_index: Some(5), ..Default::default() };
    assert_eq!(base.clone().merge(&five).z_index, Some(5));
    // Distinct values mint distinct classes on web — a shared class would
    // stack one of them wrong.
    assert_ne!(base.content_key(), five.content_key());
    assert_ne!(base.content_key(), StyleRules::default().content_key());
    let zero = StyleRules { z_index: Some(0), ..Default::default() };
    assert_ne!(zero.content_key(), StyleRules::default().content_key(), "explicit 0 is not unset");
}

#[test]
fn stacking_z_resolves_z_index_then_sticky_then_zero() {
    assert_eq!(StyleRules::default().stacking_z(), 0);
    let sticky = StyleRules { position: Some(Position::Sticky), ..Default::default() };
    assert_eq!(sticky.stacking_z(), STICKY_Z, "sticky raises without a z_index");
    let sticky_z = StyleRules { z_index: Some(7), ..sticky.clone() };
    assert_eq!(sticky_z.stacking_z(), 7, "an explicit z_index beats the sticky raise");
    let sticky_zero = StyleRules { z_index: Some(0), ..sticky };
    assert_eq!(sticky_zero.stacking_z(), 0, "an explicit 0 drops the sticky raise");
    let abs = StyleRules { position: Some(Position::Absolute), ..Default::default() };
    assert_eq!(abs.stacking_z(), 0, "positioning alone does not raise");
    assert_eq!(StyleRules { z_index: Some(3), ..Default::default() }.stacking_z(), 3);
}

/// A negative z would paint behind the parent's background in CSS, which
/// no native view can do — every backend sees 0 instead.
#[test]
fn stacking_z_clamps_negative_to_zero() {
    let neg = StyleRules { z_index: Some(-4), ..Default::default() };
    assert_eq!(neg.stacking_z(), 0);
}

#[test]
fn z_paint_order_is_ascending_and_stable() {
    assert_eq!(z_paint_order(&[]), Vec::<usize>::new());
    assert_eq!(z_paint_order(&[0.0, 0.0, 0.0]), vec![0, 1, 2], "all default: tree order");
    // The first sibling raised paints LAST; the tie between 1 and 2 keeps
    // tree order.
    assert_eq!(z_paint_order(&[2.0, 0.0, 0.0]), vec![1, 2, 0]);
    assert_eq!(z_paint_order(&[1.0, 3.0, 1.0, 0.0]), vec![3, 0, 2, 1]);
    assert_eq!(z_paint_order(&[f32::NAN, -1.0, 0.0]), vec![1, 0, 2], "NaN sorts as 0");
}

#[test]
fn content_key_distinguishes_border_style() {
    let solid = StyleRules { border_style: Some(BorderStyle::Solid), ..Default::default() };
    let dashed = StyleRules { border_style: Some(BorderStyle::Dashed), ..Default::default() };
    let dotted = StyleRules { border_style: Some(BorderStyle::Dotted), ..Default::default() };
    assert_ne!(solid.content_key(), dashed.content_key());
    assert_ne!(dashed.content_key(), dotted.content_key());
    assert_ne!(dashed.content_key(), StyleRules::default().content_key());
}

// ----- object_fit: default + merge + content_key ------------------------

/// A bare `StyleRules` leaves `object_fit` unset; backends read that as
/// the framework default `Contain`. (The default is applied at the
/// backend, not baked into the field, so an unset image inherits it
/// without every sheet carrying an explicit value.)
#[test]
fn object_fit_defaults_to_unset() {
    assert_eq!(StyleRules::default().object_fit, None);
    // The enum's own default is Contain — the value backends fall back to.
    assert_eq!(ObjectFit::default(), ObjectFit::Contain);
}

/// `object_fit` round-trips through `merge`: an overlay that sets it
/// wins; an empty overlay leaves the base value intact. Guards the
/// "merge forgets a new field" bug class (the field must be in the
/// `overlay!` list).
#[test]
fn merge_overlays_object_fit() {
    let base = StyleRules { object_fit: Some(ObjectFit::Cover), ..Default::default() };
    let unchanged = base.clone().merge(&StyleRules::default());
    assert_eq!(unchanged.object_fit, Some(ObjectFit::Cover));
    let over = StyleRules { object_fit: Some(ObjectFit::Fill), ..Default::default() };
    assert_eq!(base.merge(&over).object_fit, Some(ObjectFit::Fill));
}

/// Distinct `object_fit` values mint distinct content keys (else a Cover
/// image and a Contain image sharing a sheet shape would collide on one
/// minted class); equal values share a key; Some differs from None.
#[test]
fn content_key_distinguishes_object_fit() {
    let cover = StyleRules { object_fit: Some(ObjectFit::Cover), ..Default::default() };
    let contain = StyleRules { object_fit: Some(ObjectFit::Contain), ..Default::default() };
    let none = StyleRules::default();
    assert_ne!(cover.content_key(), contain.content_key());
    assert_ne!(cover.content_key(), none.content_key());
    assert_eq!(cover.content_key(), cover.clone().content_key());
}

// ----- object_position: default, merge, content_key, the fit rect --------

#[test]
fn object_position_defaults_to_unset_and_center() {
    assert_eq!(StyleRules::default().object_position, None);
    assert_eq!(ObjectPosition::default(), ObjectPosition::Center);
}

#[test]
fn merge_overlays_object_position() {
    let base = StyleRules { object_position: Some(ObjectPosition::Top), ..Default::default() };
    assert_eq!(base.clone().merge(&StyleRules::default()).object_position, Some(ObjectPosition::Top));
    let over = StyleRules { object_position: Some(ObjectPosition::BottomRight), ..Default::default() };
    assert_eq!(base.merge(&over).object_position, Some(ObjectPosition::BottomRight));
}

#[test]
fn content_key_distinguishes_every_object_position() {
    let keys: Vec<String> = ObjectPosition::ALL
        .iter()
        .map(|p| StyleRules { object_position: Some(*p), ..Default::default() }.content_key())
        .collect();
    for (i, a) in keys.iter().enumerate() {
        assert_ne!(*a, StyleRules::default().content_key());
        for b in &keys[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> FitRect {
    FitRect { x, y, width, height }
}

/// Cover keeps the named edge: a square image in a wide box overflows
/// vertically, and `Top` pins its top edge to the box's (the spec's
/// "cover with top keeps the top edge on every backend").
#[test]
fn cover_top_keeps_the_top_edge() {
    let r = object_fit_rect(ObjectFit::Cover, ObjectPosition::Top, (200.0, 100.0), (100.0, 100.0));
    assert_eq!(r, rect(0.0, 0.0, 200.0, 200.0));
    let r = object_fit_rect(ObjectFit::Cover, ObjectPosition::Bottom, (200.0, 100.0), (100.0, 100.0));
    assert_eq!(r, rect(0.0, -100.0, 200.0, 200.0));
    let r = object_fit_rect(ObjectFit::Cover, ObjectPosition::Center, (200.0, 100.0), (100.0, 100.0));
    assert_eq!(r, rect(0.0, -50.0, 200.0, 200.0));
}

/// Contain puts the letterbox gap opposite the named edge; the axis with
/// no gap is unaffected.
#[test]
fn contain_moves_the_letterbox() {
    let wide = (200.0, 100.0);
    let sq = (100.0, 100.0);
    assert_eq!(object_fit_rect(ObjectFit::Contain, ObjectPosition::Left, wide, sq), rect(0.0, 0.0, 100.0, 100.0));
    assert_eq!(object_fit_rect(ObjectFit::Contain, ObjectPosition::Right, wide, sq), rect(100.0, 0.0, 100.0, 100.0));
    assert_eq!(object_fit_rect(ObjectFit::Contain, ObjectPosition::Center, wide, sq), rect(50.0, 0.0, 100.0, 100.0));
    // Top on a horizontal gap: centred horizontally (CSS `center top`).
    assert_eq!(object_fit_rect(ObjectFit::Contain, ObjectPosition::Top, wide, sq), rect(50.0, 0.0, 100.0, 100.0));
    assert_eq!(
        object_fit_rect(ObjectFit::Contain, ObjectPosition::BottomRight, (100.0, 200.0), sq),
        rect(0.0, 100.0, 100.0, 100.0)
    );
}

/// Fill ignores position; degenerate sizes give the whole box.
#[test]
fn fill_and_degenerate_sizes_give_the_whole_box() {
    for p in ObjectPosition::ALL {
        assert_eq!(object_fit_rect(ObjectFit::Fill, p, (200.0, 100.0), (10.0, 50.0)), rect(0.0, 0.0, 200.0, 100.0));
    }
    assert_eq!(object_fit_rect(ObjectFit::Cover, ObjectPosition::Top, (200.0, 100.0), (0.0, 0.0)), rect(0.0, 0.0, 200.0, 100.0));
    assert_eq!(object_fit_rect(ObjectFit::Contain, ObjectPosition::Top, (0.0, 100.0), (10.0, 10.0)), rect(0.0, 0.0, 0.0, 100.0));
}

/// Each keyword's anchor matches CSS: one-edge keywords centre the other axis.
#[test]
fn object_position_anchors_match_css_keywords() {
    use ObjectPosition::*;
    let want = [
        (Center, (0.5, 0.5)),
        (Top, (0.5, 0.0)),
        (Bottom, (0.5, 1.0)),
        (Left, (0.0, 0.5)),
        (Right, (1.0, 0.5)),
        (TopLeft, (0.0, 0.0)),
        (TopRight, (1.0, 0.0)),
        (BottomLeft, (0.0, 1.0)),
        (BottomRight, (1.0, 1.0)),
    ];
    for (p, a) in want {
        assert_eq!(p.anchor(), a, "{p:?}");
    }
}

/// The visible source rect: the crop under Cover, the whole image otherwise.
#[test]
fn source_rect_is_the_visible_part_of_the_image() {
    let s = object_fit_source_rect(ObjectFit::Cover, ObjectPosition::Top, (200.0, 100.0), (100.0, 100.0));
    assert_eq!(s, rect(0.0, 0.0, 1.0, 0.5));
    let s = object_fit_source_rect(ObjectFit::Cover, ObjectPosition::Bottom, (200.0, 100.0), (100.0, 100.0));
    assert_eq!(s, rect(0.0, 0.5, 1.0, 0.5));
    let s = object_fit_source_rect(ObjectFit::Cover, ObjectPosition::Right, (100.0, 200.0), (100.0, 100.0));
    assert_eq!(s, rect(0.5, 0.0, 0.5, 1.0));
    let s = object_fit_source_rect(ObjectFit::Contain, ObjectPosition::TopLeft, (200.0, 100.0), (100.0, 100.0));
    assert_eq!(s, rect(0.0, 0.0, 1.0, 1.0));
}

/// Helper: assert a `Tokenized<Color>` resolves to a particular
/// fallback string. Tests express the visible color, not whether
/// the rule used a token vs literal.
fn color_eq(actual: &Option<Tokenized<Color>>, expected_hex: &str) {
    let value = actual
        .as_ref()
        .expect("expected Some color")
        .value();
    assert_eq!(value.0, expected_hex);
}

#[test]
fn closure_stylesheet_emits_rules() {
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules {
        background: Some(Tokenized::token("surface", Color("#fff".into()))),
        padding_top: Some(Tokenized::Literal(Length::Px(16.0))),
        ..Default::default()
    });
    let r = sheet.resolve(&VariantSet::new());
    color_eq(&r.background, "#fff");
    assert_eq!(r.padding_top, Some(Tokenized::Literal(Length::Px(16.0))));
}

#[test]
fn static_stylesheet_returns_fixed_rules() {
    let sheet = StyleSheet::r#static(StyleRules {
        background: Some(Tokenized::Literal(Color("#abc".into()))),
        ..Default::default()
    });
    let r = sheet.resolve(&VariantSet::new());
    color_eq(&r.background, "#abc");
}

#[test]
fn variant_overlays_layer_on_top_of_base() {
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules {
        background: Some(Tokenized::token("surface", Color("#fff".into()))),
        padding_top: Some(Tokenized::Literal(Length::Px(16.0))),
        ..Default::default()
    })
    .variant("size", "large", |_vs: &VariantSet| StyleRules {
        padding_top: Some(Tokenized::Literal(Length::Px(32.0))),
        ..Default::default()
    });
    let r = sheet.resolve(&VariantSet::new().with("size", "large"));
    color_eq(&r.background, "#fff");
    assert_eq!(r.padding_top, Some(Tokenized::Literal(Length::Px(32.0))));
}

#[test]
fn update_tokens_clears_resolution_cache() {
    let sheet = Rc::new(StyleSheet::new(|_vs: &VariantSet| StyleRules {
        background: Some(Tokenized::token("surface", Color("#fff".into()))),
        ..Default::default()
    }));
    let app = StyleApplication::new(sheet);

    let r1 = resolve(&app);
    color_eq(&r1.background, "#fff");

    // Subsequent resolves hit the cache and return the same Rc.
    let r2 = resolve(&app);
    assert!(Rc::ptr_eq(&r1, &r2));

    // `update_tokens` wipes the cache; the next resolve produces
    // a fresh Rc (token names are stable so the content matches).
    update_tokens(&[TokenEntry {
        name: "surface",
        value: TokenValue::Color(Color("#111".into())),
    }]);
    let r3 = resolve(&app);
    assert!(!Rc::ptr_eq(&r1, &r3));
}

#[test]
fn overrides_layer_on_top_of_base_and_variants() {
    let sheet = Rc::new(
        StyleSheet::new(|_vs: &VariantSet| StyleRules {
            background: Some(Tokenized::token("surface", Color("#fff".into()))),
            font_size: Some(Tokenized::Literal(Length::Px(14.0))),
            padding_top: Some(Tokenized::Literal(Length::Px(16.0))),
            ..Default::default()
        })
        .variant("size", "large", |_vs: &VariantSet| StyleRules {
            font_size: Some(Tokenized::Literal(Length::Px(20.0))),
            ..Default::default()
        }),
    );

    // Base only.
    let r1 = resolve(&StyleApplication::new(sheet.clone()));
    assert_eq!(r1.font_size, Some(Tokenized::Literal(Length::Px(14.0))));

    // With variant: font becomes 20.
    let r2 = resolve(&StyleApplication::new(sheet.clone()).with("size", "large"));
    assert_eq!(r2.font_size, Some(Tokenized::Literal(Length::Px(20.0))));

    // With variant + override: override wins.
    let r3 = resolve(
        &StyleApplication::new(sheet.clone())
            .with("size", "large")
            .override_font_size(17.5),
    );
    assert_eq!(r3.font_size, Some(Tokenized::Literal(Length::Px(17.5))));
    // Other properties unaffected by the override.
    assert_eq!(r3.padding_top, Some(Tokenized::Literal(Length::Px(16.0))));

    // Different override values produce distinct cache entries.
    let r4 = resolve(
        &StyleApplication::new(sheet.clone())
            .with("size", "large")
            .override_font_size(99.0),
    );
    assert_eq!(r4.font_size, Some(Tokenized::Literal(Length::Px(99.0))));
    assert!(!Rc::ptr_eq(&r3, &r4));
}

// The bulk `with_overrides` counterpart to the per-field `override_*`
// setters: a whole `StyleRules` layered on top, each set field winning over
// the sheet, and preserving any prior overrides it doesn't touch. This is
// the primitive behind idea-ui's per-slot `*_style` override props.
#[test]
fn with_overrides_layers_a_whole_rules_and_preserves_prior() {
    let sheet = Rc::new(StyleSheet::new(|_vs: &VariantSet| StyleRules {
        color: Some(Tokenized::Literal(Color("#111111".into()))),
        padding_top: Some(Tokenized::Literal(Length::Px(16.0))),
        font_size: Some(Tokenized::Literal(Length::Px(14.0))),
        ..Default::default()
    }));

    // A wholesale override wins for every field it sets; untouched sheet
    // fields (font_size) survive.
    let app = StyleApplication::new(sheet.clone()).with_overrides(StyleRules {
        color: Some(Tokenized::Literal(Color("#0b6b3a".into()))),
        padding_top: Some(Tokenized::Literal(Length::Px(0.0))),
        ..Default::default()
    });
    let r = resolve(&app);
    assert_eq!(r.color, Some(Tokenized::Literal(Color("#0b6b3a".into()))), "override color wins");
    assert_eq!(r.padding_top, Some(Tokenized::Literal(Length::Px(0.0))), "override zero-padding wins (flush)");
    assert_eq!(r.font_size, Some(Tokenized::Literal(Length::Px(14.0))), "untouched sheet field survives");

    // A prior per-field override is preserved when the bulk override doesn't
    // set that field, and beaten when it does.
    let app2 = StyleApplication::new(sheet)
        .override_color(Color("#ff0000".into()))
        .with_overrides(StyleRules {
            padding_top: Some(Tokenized::Literal(Length::Px(4.0))),
            ..Default::default()
        });
    let r2 = resolve(&app2);
    assert_eq!(r2.color, Some(Tokenized::Literal(Color("#ff0000".into()))), "prior override_color preserved");
    assert_eq!(r2.padding_top, Some(Tokenized::Literal(Length::Px(4.0))), "bulk override applied on top");
}

// ------------------------------------------------------------------
// Computed layer — runtime-evaluated `StyleRules` between variants
// and overrides. Used by open-extension variant systems where the
// modifier matrix isn't enumerable at compile time.
// ------------------------------------------------------------------

#[test]
fn computed_layer_merges_between_variants_and_overrides() {
    let sheet = Rc::new(
        StyleSheet::new(|_vs: &VariantSet| StyleRules {
            background: Some(Tokenized::token("surface", Color("#fff".into()))),
            color: Some(Tokenized::Literal(Color("#111".into()))),
            font_size: Some(Tokenized::Literal(Length::Px(14.0))),
            ..Default::default()
        })
        .variant("size", "large", |_vs: &VariantSet| StyleRules {
            font_size: Some(Tokenized::Literal(Length::Px(20.0))),
            ..Default::default()
        }),
    );

    // Computed layer sets background + color. Variant sets font_size.
    // Override sets font_size to a third value. Result should pick:
    //   background ← computed (since base+variants didn't override)
    //   color ← computed (since base set it, computed overrides)
    //   font_size ← override (override is last layer)
    let app = StyleApplication::new(sheet.clone())
        .with("size", "large")
        .with_computed("filled+danger", || StyleRules {
            background: Some(Tokenized::Literal(Color("#e5484d".into()))),
            color: Some(Tokenized::Literal(Color("#ffffff".into()))),
            ..Default::default()
        })
        .override_font_size(99.0);
    let r = resolve(&app);
    color_eq(&r.background, "#e5484d");
    color_eq(&r.color, "#ffffff");
    assert_eq!(r.font_size, Some(Tokenized::Literal(Length::Px(99.0))));
}

#[test]
fn computed_layer_shares_cache_entry_across_equivalent_keys() {
    let sheet = Rc::new(StyleSheet::new(|_vs: &VariantSet| StyleRules {
        ..Default::default()
    }));

    // Two separate apps with the same computed key produce closures
    // that return equivalent StyleRules. The framework must reuse a
    // single cached Rc<StyleRules> — that's what makes 1000 buttons
    // with `tone=Danger, variant=Filled, size=Md` materialize one
    // class on the backend, not 1000.
    let make_app = || {
        StyleApplication::new(sheet.clone()).with_computed("filled+danger+md", || StyleRules {
            background: Some(Tokenized::Literal(Color("#e5484d".into()))),
            ..Default::default()
        })
    };
    let r1 = resolve(&make_app());
    let r2 = resolve(&make_app());
    assert!(
        Rc::ptr_eq(&r1, &r2),
        "equal computed keys must share the cached Rc<StyleRules>",
    );
}

#[test]
fn computed_layer_distinct_keys_produce_distinct_cache_entries() {
    let sheet = Rc::new(StyleSheet::new(|_vs: &VariantSet| StyleRules {
        ..Default::default()
    }));

    let app_a = StyleApplication::new(sheet.clone()).with_computed("filled+danger", || StyleRules {
        background: Some(Tokenized::Literal(Color("#e5484d".into()))),
        ..Default::default()
    });
    let app_b = StyleApplication::new(sheet.clone()).with_computed("filled+success", || StyleRules {
        background: Some(Tokenized::Literal(Color("#3ba55d".into()))),
        ..Default::default()
    });

    let r_a = resolve(&app_a);
    let r_b = resolve(&app_b);
    assert!(!Rc::ptr_eq(&r_a, &r_b));
    color_eq(&r_a.background, "#e5484d");
    color_eq(&r_b.background, "#3ba55d");
}

#[test]
fn computed_layer_reruns_after_token_update() {
    // Closure reads a token-backed value. After `update_tokens`
    // wipes the cache, the next resolve must re-run the closure so
    // theme-dependent reads pick up the new value. This is the
    // mechanism that makes a custom Tone re-render correctly on
    // light/dark swap.
    let sheet = Rc::new(StyleSheet::new(|_vs: &VariantSet| StyleRules {
        ..Default::default()
    }));
    let app = StyleApplication::new(sheet).with_computed("hype-tone", || StyleRules {
        background: Some(Tokenized::token(
            "tone-hype-fill-bg",
            Color("#ff00aa".into()),
        )),
        ..Default::default()
    });

    let r1 = resolve(&app);
    // Same key + no cache wipe → same Rc.
    let r2 = resolve(&app);
    assert!(Rc::ptr_eq(&r1, &r2));

    // Token update wipes the cache. The closure re-runs; the
    // returned `StyleRules` carries the same token name (so the
    // resolved class name is theme-stable), but its `Rc` identity
    // is fresh.
    update_tokens(&[TokenEntry {
        name: "tone-hype-fill-bg",
        value: TokenValue::Color(Color("#cc0088".into())),
    }]);
    let r3 = resolve(&app);
    assert!(!Rc::ptr_eq(&r1, &r3));
    // Token name is preserved (theme-stable identity) even though
    // a fresh closure execution constructed the value.
    assert_eq!(
        r3.background.as_ref().and_then(|t| t.name()),
        Some("tone-hype-fill-bg"),
    );
}

#[test]
fn computed_layer_fast_path_disabled_when_attached() {
    // The fast path (sheet.lookup_variant) skips the resolution
    // cache entirely and would miss the computed layer. The fast
    // path must therefore be disabled whenever a computed layer is
    // present — verify by attaching a computed layer that shadows a
    // variant's property and confirming the computed value wins.
    let sheet = Rc::new(
        StyleSheet::new(|_vs: &VariantSet| StyleRules {
            color: Some(Tokenized::Literal(Color("#000000".into()))),
            ..Default::default()
        })
        .variant("size", "large", |_vs: &VariantSet| StyleRules {
            color: Some(Tokenized::Literal(Color("#222222".into()))),
            ..Default::default()
        }),
    );

    let app = StyleApplication::new(sheet)
        .with("size", "large")
        .with_computed("custom-color", || StyleRules {
            color: Some(Tokenized::Literal(Color("#ff00aa".into()))),
            ..Default::default()
        });
    let r = resolve(&app);
    color_eq(&r.color, "#ff00aa");
}

#[test]
fn variant_default_applies_when_axis_unselected() {
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules {
        padding_top: Some(Tokenized::Literal(Length::Px(8.0))),
        ..Default::default()
    })
    .variant("size", "small", |_vs: &VariantSet| StyleRules {
        padding_top: Some(Tokenized::Literal(Length::Px(4.0))),
        ..Default::default()
    })
    .variant("size", "large", |_vs: &VariantSet| StyleRules {
        padding_top: Some(Tokenized::Literal(Length::Px(16.0))),
        ..Default::default()
    })
    .variant_default("size", "large");

    // Call site omits `size` → default "large" applies → padding 16.
    let r = sheet.resolve(&VariantSet::new());
    assert_eq!(r.padding_top, Some(Tokenized::Literal(Length::Px(16.0))));

    // Call site picks "small" → padding 4.
    let r2 = sheet.resolve(&VariantSet::new().with("size", "small"));
    assert_eq!(r2.padding_top, Some(Tokenized::Literal(Length::Px(4.0))));
}

#[test]
fn compound_variant_applies_only_when_all_match() {
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .variant("size", "large", |_vs: &VariantSet| StyleRules {
            padding_top: Some(Tokenized::Literal(Length::Px(16.0))),
            ..Default::default()
        })
        .variant("kind", "primary", |_vs: &VariantSet| StyleRules {
            background: Some(Tokenized::Literal(Color("primary-bg".into()))),
            ..Default::default()
        })
        .compound(
            vec![("size", "large"), ("kind", "primary")],
            |_vs: &VariantSet| StyleRules {
                font_size: Some(Tokenized::Literal(Length::Px(24.0))),
                ..Default::default()
            },
        );

    // Only size=large → compound NOT applied.
    let r1 = sheet.resolve(&VariantSet::new().with("size", "large"));
    assert_eq!(r1.padding_top, Some(Tokenized::Literal(Length::Px(16.0))));
    assert_eq!(r1.font_size, None);

    // Both axes match → compound APPLIED.
    let r2 = sheet.resolve(
        &VariantSet::new().with("size", "large").with("kind", "primary"),
    );
    assert_eq!(r2.padding_top, Some(Tokenized::Literal(Length::Px(16.0))));
    color_eq(&r2.background, "primary-bg");
    assert_eq!(r2.font_size, Some(Tokenized::Literal(Length::Px(24.0))));
}

#[test]
fn variant_keys_lists_every_axis_value() {
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .variant("size", "small", |_vs: &VariantSet| StyleRules::default())
        .variant("size", "large", |_vs: &VariantSet| StyleRules::default())
        .variant("kind", "primary", |_vs: &VariantSet| StyleRules::default());
    let mut keys = sheet.variant_keys();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            ("kind".to_string(), "primary".to_string()),
            ("size".to_string(), "large".to_string()),
            ("size".to_string(), "small".to_string()),
        ]
    );
}

#[test]
fn resolve_memoizes_same_inputs() {
    let sheet = Rc::new(StyleSheet::r#static(StyleRules {
        background: Some(Tokenized::Literal(Color("#abc".into()))),
        ..Default::default()
    }));
    let app = StyleApplication::new(sheet);
    let r1 = resolve(&app);
    let r2 = resolve(&app);
    assert!(Rc::ptr_eq(&r1, &r2));
}

/// **The core invariant of the tokenization rework**: two
/// stylesheets producing the same token references must hash to
/// the same content key regardless of installed token values.
/// Shadow and gradient-stop colors key like `background`: a token keys by
/// NAME, so a glow minted under one theme is the same class under every
/// theme (premint emits it as `var()` and the swap re-tints it); a literal
/// keys by its raw value exactly as it did when the field was a plain
/// `Color`, so existing minted class names don't move.
#[test]
fn shadow_and_gradient_token_colors_have_theme_stable_content_keys() {
    let glow = |fallback: &str| StyleRules {
        shadow: Some(Shadow { x: 0.0, y: 0.0, blur: 12.0, color: Tokenized::token("glow", Color(fallback.into())) }),
        text_shadow: Some(Shadow { x: 0.0, y: 0.0, blur: 4.0, color: Tokenized::token("glow", Color(fallback.into())) }),
        background_gradient: Some(Gradient {
            kind: GradientKind::Linear { angle_deg: 90.0 },
            stops: vec![GradientStop { offset: 0.0, color: Tokenized::token("grad", Color(fallback.into())) }],
        }),
        ..Default::default()
    };
    assert_eq!(glow("#ff00ff").content_key(), glow("#00ffff").content_key());

    let literal = |c: &str| StyleRules {
        shadow: Some(Shadow { x: 0.0, y: 0.0, blur: 12.0, color: Color(c.into()).into() }),
        ..Default::default()
    };
    assert_ne!(literal("#ff00ff").content_key(), literal("#00ffff").content_key());
    assert!(literal("#ff00ff").content_key().contains("#ff00ff;"), "literal key unchanged");
    assert_ne!(literal("#ff00ff").content_key(), glow("#ff00ff").content_key(), "token != literal");
}

#[test]
fn tokenized_rules_have_token_stable_content_keys() {
    let sheet_a = StyleSheet::new(|_vs: &VariantSet| StyleRules {
        background: Some(Tokenized::token("surface", Color("#fff".into()))),
        ..Default::default()
    });
    let sheet_b = StyleSheet::new(|_vs: &VariantSet| StyleRules {
        background: Some(Tokenized::token("surface", Color("#111".into()))),
        ..Default::default()
    });
    let r_a = sheet_a.resolve(&VariantSet::new());
    let r_b = sheet_b.resolve(&VariantSet::new());
    assert_eq!(r_a.content_key(), r_b.content_key());
    // Sanity: the *fallbacks* differ so we know the test is real.
    assert_ne!(r_a.background.as_ref().unwrap().value().0,
               r_b.background.as_ref().unwrap().value().0);
}

/// Literal values should NOT collide with token references that
/// happen to share a string. The content key encoder tags
/// literals with `L:` and tokens with `T:` to disambiguate.
#[test]
fn literal_and_token_with_same_string_have_distinct_keys() {
    let lit_rules = StyleRules {
        background: Some(Tokenized::Literal(Color("surface".into()))),
        ..Default::default()
    };
    let tok_rules = StyleRules {
        background: Some(Tokenized::token("surface", Color("anything".into()))),
        ..Default::default()
    };
    assert_ne!(lit_rules.content_key(), tok_rules.content_key());
}

// -----------------------------------------------------------------
// Per-token reactivity (TOKEN_REGISTRY / Tokenized::resolve)
// -----------------------------------------------------------------
//
// Tests use globally-unique token names ("tk_<test>_<token>") to
// avoid cross-test contamination from the thread-local registry —
// the registry persists across tests on the same thread because
// it lives outside any `Scope`.

#[test]
fn install_tokens_populates_registry_and_resolve_returns_installed_value() {
    install_tokens(&[
        TokenEntry {
            name: "tk_install_color",
            value: TokenValue::Color(Color("#123".into())),
        },
        TokenEntry {
            name: "tk_install_len",
            value: TokenValue::Length(Length::Px(24.0)),
        },
        TokenEntry {
            name: "tk_install_num",
            value: TokenValue::Number(0.5),
        },
    ]);

    let c: Tokenized<Color> = Tokenized::token("tk_install_color", Color("#fff".into()));
    let l: Tokenized<Length> = Tokenized::token("tk_install_len", Length::Px(0.0));
    let n: Tokenized<f32> = Tokenized::token("tk_install_num", 0.0);
    assert_eq!(c.resolve().0, "#123");
    assert_eq!(l.resolve(), Length::Px(24.0));
    assert_eq!(n.resolve(), 0.5);
}

#[test]
fn resolve_literal_returns_value_and_does_not_touch_registry() {
    let c: Tokenized<Color> = Tokenized::Literal(Color("#abc".into()));
    assert_eq!(c.resolve().0, "#abc");
    let l: Tokenized<Length> = Tokenized::Literal(Length::Px(8.0));
    assert_eq!(l.resolve(), Length::Px(8.0));
    let n: Tokenized<f32> = Tokenized::Literal(7.5);
    assert_eq!(n.resolve(), 7.5);
}

#[test]
fn resolve_uninstalled_token_returns_fallback() {
    // Token name never installed — resolve still works and lazily
    // creates a registry entry seeded with the fallback so subsequent
    // `update_tokens` for the same name can propagate.
    //
    // Install a *different* token first so the thread is marked
    // themed; the permissive lazy-fallback semantics we're
    // exercising apply to individual missing tokens, not to a
    // totally-unthemed thread.
    install_tokens(&[TokenEntry {
        name: "tk_uninstalled_sentinel",
        value: TokenValue::Color(Color("#000".into())),
    }]);
    let c: Tokenized<Color> = Tokenized::token("tk_uninstalled", Color("#fall".into()));
    assert_eq!(c.resolve().0, "#fall");
}

/// Regression test for the `with_or_create_token_signal` scope-adoption
/// audit finding. Token signals stashed in the thread-local
/// `TOKEN_REGISTRY` must outlive any render scope — they're the
/// theme system's authoritative store and need thread lifetime to
/// survive re-mounts (hot reload, fixture teardown, page-rebuild
/// in dev tools).
///
/// Bug before fix: `Signal::new` inside `with_or_create_token_signal`
/// gets registered with the currently-active `Scope`. When that
/// scope drops (e.g. app unmount), the slot is freed but
/// `TOKEN_REGISTRY` still holds a stale `Signal` handle. The next
/// resolve of the same token either panics with
/// "signal used after its scope was dropped" or — worse — silently
/// hits a recycled slot of an unrelated signal.
#[test]
fn token_signal_survives_creating_scope_drop() {
    use crate::reactive::{with_scope, Scope};

    // Use a unique token name so this test doesn't collide with the
    // other registry-touching tests (registry is process-wide).
    const NAME: &str = "tk_scope_survival_color";

    // Mark the thread as themed. The bug under test is about lazy
    // creation of a *single missing* token's signal slot, not about
    // a totally-unthemed thread.
    install_tokens(&[TokenEntry {
        name: "tk_scope_survival_sentinel",
        value: TokenValue::Color(Color("#000".into())),
    }]);

    // First read happens inside scope A. Resolves the token, which
    // creates the registry signal lazily.
    {
        let mut scope_a = Scope::new();
        with_scope(&mut scope_a, || {
            let c: Tokenized<Color> = Tokenized::token(NAME, Color("#aaa".into()));
            let v = c.resolve();
            assert_eq!(v.0, "#aaa", "first resolve returns the fallback");
        });
        // scope_a drops here. With the bug, the token signal's
        // arena slot is freed; the registry still holds the stale
        // Signal handle.
    }

    // Second read happens inside an unrelated scope B. Must NOT
    // panic — the token registry is supposed to be thread-lifetime.
    let mut scope_b = Scope::new();
    let observed = with_scope(&mut scope_b, || {
        let c: Tokenized<Color> = Tokenized::token(NAME, Color("#bbb".into()));
        c.resolve()
    });
    // We expect the fallback that was installed on the first
    // resolve to still be returned (registry preserved its
    // contents). What we don't expect is a panic.
    assert_eq!(
        observed.0, "#aaa",
        "second resolve must return the originally-installed fallback, \
         proving the token signal outlived its creating scope"
    );

    // `update_tokens` should also work after the creator scope dropped.
    update_tokens(&[TokenEntry {
        name: NAME,
        value: TokenValue::Color(Color("#ccc".into())),
    }]);
    let mut scope_c = Scope::new();
    let updated = with_scope(&mut scope_c, || {
        let c: Tokenized<Color> = Tokenized::token(NAME, Color("#bbb".into()));
        c.resolve()
    });
    assert_eq!(
        updated.0, "#ccc",
        "update_tokens through the registry-stashed signal must still work \
         after the creating scope dropped"
    );
}

/// `update_tokens(["a"])` must fire only the signal for `"a"` — the
/// signal for `"b"` stays still. This is the per-token isolation
/// invariant at the signal layer.
#[test]
fn update_tokens_fires_only_changed_token_signal() {
    use std::cell::Cell;
    use std::rc::Rc;

    install_tokens(&[
        TokenEntry {
            name: "tk_isolate_a",
            value: TokenValue::Color(Color("#a0".into())),
        },
        TokenEntry {
            name: "tk_isolate_b",
            value: TokenValue::Color(Color("#b0".into())),
        },
    ]);

    let a_runs = Rc::new(Cell::new(0u32));
    let b_runs = Rc::new(Cell::new(0u32));
    let a_runs_c = a_runs.clone();
    let b_runs_c = b_runs.clone();

    let tok_a: Tokenized<Color> =
        Tokenized::token("tk_isolate_a", Color("#fall".into()));
    let tok_b: Tokenized<Color> =
        Tokenized::token("tk_isolate_b", Color("#fall".into()));

    let _ea = crate::Effect::new(move || {
        let _ = tok_a.resolve();
        a_runs_c.set(a_runs_c.get() + 1);
    });
    let _eb = crate::Effect::new(move || {
        let _ = tok_b.resolve();
        b_runs_c.set(b_runs_c.get() + 1);
    });
    assert_eq!(a_runs.get(), 1, "effect A fired once on install");
    assert_eq!(b_runs.get(), 1, "effect B fired once on install");

    update_tokens(&[TokenEntry {
        name: "tk_isolate_a",
        value: TokenValue::Color(Color("#a1".into())),
    }]);
    assert_eq!(a_runs.get(), 2, "effect A re-fires on its token's update");
    assert_eq!(b_runs.get(), 1, "effect B did NOT re-fire on A's update");

    update_tokens(&[TokenEntry {
        name: "tk_isolate_b",
        value: TokenValue::Color(Color("#b1".into())),
    }]);
    assert_eq!(a_runs.get(), 2, "effect A unchanged by B's update");
    assert_eq!(
        b_runs.get(),
        2,
        "effect B re-fires on its token's update"
    );
}

/// **Load-bearing test for the whole refactor.** A styled-effect-
/// like setup: a `Tokenized::resolve()` read inside an Effect
/// subscribes that effect to ONLY the specific token signal — so
/// an `update_tokens` for a *different* token leaves the effect
/// untouched. This is the property that lets a 10k-row scoreboard
/// avoid waking nodes that don't reference the changed token.
#[test]
fn per_token_isolation_in_styled_effect() {
    use std::cell::Cell;
    use std::rc::Rc;

    install_tokens(&[
        TokenEntry {
            name: "tk_styled_a",
            value: TokenValue::Color(Color("#aaaaaa".into())),
        },
        TokenEntry {
            name: "tk_styled_b",
            value: TokenValue::Color(Color("#bbbbbb".into())),
        },
    ]);

    // Effect that reads ONLY token A (like a node whose stylesheet
    // references `tk_styled_a` for background).
    let runs = Rc::new(Cell::new(0u32));
    let last_value = Rc::new(Cell::new(String::new()));
    let runs_c = runs.clone();
    let last_value_c = last_value.clone();
    let tok_a: Tokenized<Color> =
        Tokenized::token("tk_styled_a", Color("#fff".into()));
    let _e = crate::Effect::new(move || {
        // Mirror what a backend's apply_style does — resolve the
        // tokenized property to a concrete value.
        let resolved = tok_a.resolve();
        last_value_c.set(resolved.0);
        runs_c.set(runs_c.get() + 1);
    });
    assert_eq!(runs.get(), 1, "initial run on install");
    assert_eq!(last_value.take(), "#aaaaaa");

    // Update an UNRELATED token (B). Our effect must NOT re-fire.
    update_tokens(&[TokenEntry {
        name: "tk_styled_b",
        value: TokenValue::Color(Color("#b1b1b1".into())),
    }]);
    assert_eq!(
        runs.get(),
        1,
        "styled effect reading only tk_styled_a must not wake on tk_styled_b updates"
    );

    // Update the SUBSCRIBED token (A). Effect re-fires with new value.
    update_tokens(&[TokenEntry {
        name: "tk_styled_a",
        value: TokenValue::Color(Color("#a1a1a1".into())),
    }]);
    assert_eq!(runs.get(), 2, "styled effect re-fires on its own token");
    assert_eq!(last_value.take(), "#a1a1a1");
}

#[test]
fn update_tokens_before_install_is_permissive() {
    // Calling update_tokens for a never-installed name creates
    // the registry entry — subsequent resolves see the value.
    update_tokens(&[TokenEntry {
        name: "tk_permissive",
        value: TokenValue::Length(Length::Px(99.0)),
    }]);
    let t: Tokenized<Length> = Tokenized::token("tk_permissive", Length::Px(0.0));
    assert_eq!(t.resolve(), Length::Px(99.0));
}

#[test]
fn resolve_with_wrong_variant_falls_back() {
    // Install a token as Length, then read via Tokenized<Color>.
    // Should return the fallback (and emit a debug eprintln in
    // debug builds — not asserted to avoid coupling).
    install_tokens(&[TokenEntry {
        name: "tk_wrong_variant",
        value: TokenValue::Length(Length::Px(10.0)),
    }]);
    let c: Tokenized<Color> = Tokenized::token("tk_wrong_variant", Color("#fb".into()));
    assert_eq!(c.resolve().0, "#fb");
}

/// Regression test for the "native aborts when no theme is installed"
/// report (Whiteboard Pro feedback, 2026-06): an app that styles with
/// literal colors — or just leans on primitive default tokens like
/// `color-text` — and never calls `install_theme` rendered fine on web
/// (`var(--color-text, #1a1a1f)`) but `SIGABRT`-ed deep in style
/// resolution on macOS via a `debug_assert!` tripwire.
///
/// Resolving a `Tokenized::Token` on a thread with no installed theme
/// must return the embedded fallback and **never panic**, matching the
/// web backend (CLAUDE.md §7: backends converge in output). The
/// cross-thread footgun the tripwire originally guarded is now a
/// debug-only *warning* (see `debug_warn_resolve_on_unthemed_thread`),
/// not an abort.
///
/// Spawning a fresh, never-themed thread is the only way to
/// deterministically exercise an unthemed thread — the test runner
/// reuses threads across tests and the parent thread gets themed by
/// the other registry-touching tests in this module. The assertion
/// holds in both debug and release builds (the behavior is identical),
/// so this test is intentionally *not* `#[cfg(debug_assertions)]`.
#[test]
fn resolve_on_unthemed_thread_falls_back_without_panicking() {
    let handle = std::thread::Builder::new()
        .name("unthemed_resolve_thread".into())
        .spawn(|| {
            let c: Tokenized<Color> =
                Tokenized::token("tk_unthemed_thread", Color("#fall".into()));
            // Must return the fallback, not panic.
            c.resolve().0
        })
        .expect("spawn worker thread");

    let resolved = handle
        .join()
        .expect("resolving a token on an unthemed thread must not panic");
    assert_eq!(
        resolved, "#fall",
        "resolving a token on an unthemed thread must return the literal \
         fallback — native must match the web backend's silent \
         `var(--name, fallback)` behavior"
    );
}

/// Regression test for the "border width type uniformity" papercut
/// (Whiteboard Pro feedback): `border_*_width` is `Tokenized<f32>`
/// while every other length field is `Tokenized<Length>`, so passing
/// a `Length` used to fail with a confusing trait error. A `Length`
/// now coerces into `Tokenized<f32>` — pixels pass through; percent
/// and auto are invalid for a border and collapse to `0.0`.
#[test]
fn length_coerces_into_tokenized_f32_for_border_widths() {
    let px: Tokenized<f32> = Length::Px(2.5).into();
    assert_eq!(px.resolve(), 2.5);

    // Percent/Auto are meaningless for a border → 0.0 (not a panic,
    // not a type error).
    let pct: Tokenized<f32> = Length::Percent(50.0).into();
    assert_eq!(pct.resolve(), 0.0);
    let auto: Tokenized<f32> = Length::Auto.into();
    assert_eq!(auto.resolve(), 0.0);
}

// -----------------------------------------------------------------
// FontFamily + typeface registration
// -----------------------------------------------------------------

// `face!` embeds via `include_bytes!`, so its src paths must
// point at real files. We use sibling `runtime-shared` sources
// as test-only embed targets — the bytes are irrelevant; the
// tests only exercise `Typeface`/`FontFamily` identity + struct
// shape.
fn sample_typeface() -> crate::assets::Typeface {
    crate::typeface! {
        name: "TestSans",
        faces: [
            crate::face!(weight: FontWeight::Normal, style: FontStyle::Normal,
                         src: "../assets.rs"),
            crate::face!(weight: FontWeight::Bold, style: FontStyle::Normal,
                         src: "../lib.rs"),
        ],
        fallback: crate::assets::SystemFallback::SansSerif,
    }
}

fn other_typeface() -> crate::assets::Typeface {
    crate::typeface! {
        name: "TestMono",
        faces: [
            crate::face!(weight: FontWeight::Normal, style: FontStyle::Normal,
                         src: "../reactive.rs"),
        ],
        fallback: crate::assets::SystemFallback::Monospace,
    }
}

#[test]
fn font_family_from_string_and_str_produce_system() {
    let from_str: FontFamily = "Helvetica".into();
    let from_string: FontFamily = String::from("Helvetica").into();
    assert_eq!(from_str, FontFamily::System("Helvetica".to_string()));
    assert_eq!(from_string, from_str);
}

// The deleted-`typeface!` DX warning's pure decision. Gated on
// `debug_assertions` because `should_warn_for_system_font` itself is
// debug-only (the whole guardrail compiles out in release).
#[cfg(debug_assertions)]
#[test]
fn should_warn_for_system_font_decision_table() {
    use super::should_warn_for_system_font;
    use rustc_hash::FxHashSet;

    let registered: FxHashSet<&'static str> = ["Inter", "Source Code Pro"]
        .into_iter()
        .collect();

    // Bare, unregistered, non-generic → looks like a removed
    // `typeface!` registration. WARN.
    assert!(should_warn_for_system_font("Roboto Mono", &registered));
    assert!(should_warn_for_system_font("MyCustomFace", &registered));

    // Registered typeface family → resolves fine, no warning.
    assert!(!should_warn_for_system_font("Inter", &registered));
    assert!(!should_warn_for_system_font("Source Code Pro", &registered));

    // Known generic / system families → intentional, no warning
    // (case-insensitive).
    assert!(!should_warn_for_system_font("sans-serif", &registered));
    assert!(!should_warn_for_system_font("serif", &registered));
    assert!(!should_warn_for_system_font("monospace", &registered));
    assert!(!should_warn_for_system_font("system-ui", &registered));
    assert!(!should_warn_for_system_font("-apple-system", &registered));
    assert!(!should_warn_for_system_font("BlinkMacSystemFont", &registered));
    assert!(!should_warn_for_system_font("Segoe UI", &registered));
    assert!(!should_warn_for_system_font("ARIAL", &registered));

    // Comma stack → explicit fallback list, never a bare face.
    assert!(!should_warn_for_system_font("Inter, sans-serif", &registered));
    assert!(!should_warn_for_system_font(
        "NotRegistered, sans-serif",
        &registered
    ));

    // Empty / whitespace → nothing actionable.
    assert!(!should_warn_for_system_font("", &registered));
    assert!(!should_warn_for_system_font("   ", &registered));

    // Quoted bare generic is still recognized as generic.
    assert!(!should_warn_for_system_font("\"sans-serif\"", &registered));
    // Quoted registered family is still recognized as registered.
    assert!(!should_warn_for_system_font("\"Inter\"", &registered));
    // Quoted unregistered non-generic still warns.
    assert!(should_warn_for_system_font("\"Ghost\"", &registered));

    // Surrounding whitespace is trimmed before matching.
    assert!(!should_warn_for_system_font("  Inter  ", &registered));
}

#[test]
fn font_family_from_typeface_wraps_value() {
    let tf = sample_typeface();
    let ff: FontFamily = tf.into();
    match ff {
        FontFamily::Typeface(t) => assert_eq!(t.id, tf.id),
        _ => panic!("expected Typeface variant"),
    }
}

#[test]
fn font_family_eq_by_typeface_id_not_struct() {
    let tf = sample_typeface();
    // Same id but synthetic struct missing the static metadata —
    // exercises the manual `PartialEq` that compares on id only.
    let synthetic = crate::assets::Typeface {
        id: tf.id,
        family_name: "",
        faces: &[],
        fallback: crate::assets::SystemFallback::None,
    };
    let a = FontFamily::Typeface(tf);
    let b = FontFamily::Typeface(synthetic);
    assert_eq!(a, b);
}

#[test]
fn font_family_system_and_typeface_never_equal() {
    let tf = sample_typeface();
    let a = FontFamily::System("X".to_string());
    let b = FontFamily::Typeface(tf);
    assert_ne!(a, b);
}

#[test]
fn font_family_hash_matches_eq() {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    fn hash<T: Hash>(t: &T) -> u64 {
        let mut h = DefaultHasher::new();
        t.hash(&mut h);
        h.finish()
    }

    let tf = sample_typeface();
    let a = FontFamily::Typeface(tf);
    let synthetic = crate::assets::Typeface {
        id: tf.id,
        family_name: "different-but-same-id",
        faces: &[],
        fallback: crate::assets::SystemFallback::None,
    };
    let b = FontFamily::Typeface(synthetic);
    assert_eq!(a, b);
    assert_eq!(hash(&a), hash(&b), "equal values must hash equal");

    let s1 = FontFamily::System("X".to_string());
    let s2 = FontFamily::System("X".to_string());
    assert_eq!(hash(&s1), hash(&s2));
    let s3 = FontFamily::System("Y".to_string());
    assert_ne!(hash(&s1), hash(&s3));
}

#[test]
fn content_key_typeface_distinct_from_same_named_system() {
    let tf = sample_typeface();
    let from_typeface = StyleRules {
        font_family: Some(FontFamily::Typeface(tf)),
        ..Default::default()
    };
    let from_system = StyleRules {
        font_family: Some(FontFamily::System(tf.family_name.to_string())),
        ..Default::default()
    };
    // A typeface and a same-name system reference describe
    // semantically different things (the typeface registration is
    // a separate backend artifact). Content keys must differ so
    // the backend doesn't conflate them.
    assert_ne!(from_typeface.content_key(), from_system.content_key());
}

#[test]
fn content_key_same_typeface_collapses_to_same_key() {
    let tf = sample_typeface();
    let a = StyleRules {
        font_family: Some(FontFamily::Typeface(tf)),
        ..Default::default()
    };
    let b = StyleRules {
        font_family: Some(FontFamily::Typeface(tf)),
        ..Default::default()
    };
    assert_eq!(a.content_key(), b.content_key());
}

#[test]
fn ensure_typefaces_registered_dedups_by_id() {
    // Two rules referencing the same typeface — register
    // callbacks fire exactly once. Different typefaces in the
    // same call register separately.
    let tf_a = sample_typeface();
    let tf_b = other_typeface();
    let rules: Vec<Rc<StyleRules>> = vec![
        Rc::new(StyleRules {
            font_family: Some(FontFamily::Typeface(tf_a)),
            ..Default::default()
        }),
        Rc::new(StyleRules {
            font_family: Some(FontFamily::Typeface(tf_a)),
            ..Default::default()
        }),
        Rc::new(StyleRules {
            font_family: Some(FontFamily::Typeface(tf_b)),
            ..Default::default()
        }),
        // System reference — must NOT trigger registration.
        Rc::new(StyleRules {
            font_family: Some(FontFamily::System("system-ui".to_string())),
            ..Default::default()
        }),
    ];
    let mut asset_calls: Vec<crate::assets::AssetId> = Vec::new();
    let mut typeface_calls: Vec<TypefaceId> = Vec::new();
    ensure_typefaces_registered_with(
        &rules,
        |id, kind, _src| {
            assert_eq!(kind, crate::assets::AssetTag::Font);
            asset_calls.push(id);
        },
        |id, _name, _faces, _fallback| {
            typeface_calls.push(id);
        },
    );
    // 2 faces for tf_a + 1 face for tf_b = 3 asset registrations.
    assert_eq!(asset_calls.len(), 3);
    assert_eq!(typeface_calls, vec![tf_a.id, tf_b.id]);

    // A *second* call for an overlapping set is a no-op for the
    // already-seen typeface. tf_b would also dedup, so a re-call
    // with [tf_a, tf_b] only fires for items already registered:
    // both are known → zero new calls.
    let mut asset_calls2: Vec<crate::assets::AssetId> = Vec::new();
    let mut typeface_calls2: Vec<TypefaceId> = Vec::new();
    ensure_typefaces_registered_with(
        &rules,
        |id, _, _| asset_calls2.push(id),
        |id, _, _, _| typeface_calls2.push(id),
    );
    assert!(asset_calls2.is_empty(), "no new asset registrations on dedup");
    assert!(typeface_calls2.is_empty(), "no new typeface registrations on dedup");
}

// ====================================================================
// Gradient merge + content_key + RadialExtent + aspect_ratio
//
// Regression tests for the "manual `overlay!()` macro silently
// drops new fields" bug class. `merge()` and `content_key()` are
// hand-listed; the welcome example's vignette pulse went dark on
// web for an entire release because `background_gradient` was
// omitted from `merge`'s list, and the resolved StyleRules
// backends received had `background_gradient: None` despite the
// sheet declaring one.
//
// These tests pin the property "every gradient-relevant field
// round-trips through merge AND distinguishes content_key" so
// any future field addition that forgets either path fails
// loudly in CI.
// ====================================================================

/// Helper: a Linear gradient with one stop. Specific values
/// don't matter for the merge/key tests; we just need a
/// distinct, recognizable `Some(Gradient)`.
fn linear_gradient(angle_deg: f32) -> Gradient {
    Gradient {
        kind: GradientKind::Linear { angle_deg },
        stops: vec![GradientStop {
            offset: 0.0,
            color: Color("#000".into()).into(),
        }],
    }
}

fn radial_gradient(radius: f32, extent: RadialExtent) -> Gradient {
    Gradient {
        kind: GradientKind::Radial {
            center: (0.5, 0.5),
            radius,
            extent,
        },
        stops: vec![GradientStop {
            offset: 0.0,
            color: Color("#000".into()).into(),
        }],
    }
}

/// `merge` must carry `background_gradient` from `other` when
/// `self` has none. This was the original gradient bug — `merge`
/// stripped the field, so backends got `None` and animation
/// snapshotting silently failed.
#[test]
fn merge_overlays_background_gradient_onto_empty_base() {
    let base = StyleRules::default();
    let overlay = StyleRules {
        background_gradient: Some(linear_gradient(45.0)),
        ..Default::default()
    };
    let merged = base.merge(&overlay);
    assert!(
        merged.background_gradient.is_some(),
        "merge dropped background_gradient on empty-base + Some-overlay; \
         this is the welcome-vignette bug class — verify the overlay! \
         macro lists `background_gradient`",
    );
    assert_eq!(
        merged.background_gradient.as_ref().unwrap(),
        &linear_gradient(45.0),
    );
}

/// `merge` must NOT clobber a base gradient when `other` has
/// none. (`overlay!` only overwrites when the other field is
/// `Some`; verifying we didn't accidentally write the wrong
/// branch.)
#[test]
fn merge_keeps_base_gradient_when_overlay_has_none() {
    let base = StyleRules {
        background_gradient: Some(linear_gradient(30.0)),
        ..Default::default()
    };
    let overlay = StyleRules::default();
    let merged = base.merge(&overlay);
    assert_eq!(
        merged.background_gradient.as_ref().unwrap(),
        &linear_gradient(30.0),
        "an empty overlay must not strip the base gradient",
    );
}

/// When both base and overlay set a gradient, overlay wins.
/// Standard `overlay!()` semantics — the existence of this
/// behaviour for gradient is what makes state-overlay
/// transitions on gradient backgrounds work.
#[test]
fn merge_overlay_gradient_wins_over_base_gradient() {
    let base = StyleRules {
        background_gradient: Some(linear_gradient(0.0)),
        ..Default::default()
    };
    let overlay = StyleRules {
        background_gradient: Some(linear_gradient(90.0)),
        ..Default::default()
    };
    let merged = base.merge(&overlay);
    assert_eq!(
        merged.background_gradient.as_ref().unwrap(),
        &linear_gradient(90.0),
    );
}

/// `content_key` must distinguish two gradients that differ
/// only in angle. Pre-fix, two distinct gradients could collide
/// on the same minted CSS class because `content_key` ignored
/// the gradient field entirely.
#[test]
fn content_key_differentiates_gradients_by_angle() {
    let a = StyleRules {
        background_gradient: Some(linear_gradient(0.0)),
        ..Default::default()
    };
    let b = StyleRules {
        background_gradient: Some(linear_gradient(45.0)),
        ..Default::default()
    };
    assert_ne!(
        a.content_key(),
        b.content_key(),
        "content_key must hash the angle so distinct gradients don't share a class",
    );
}

/// content_key must distinguish Linear from Radial even when
/// they're otherwise unrelated.
#[test]
fn content_key_differentiates_linear_vs_radial() {
    let lin = StyleRules {
        background_gradient: Some(linear_gradient(45.0)),
        ..Default::default()
    };
    let rad = StyleRules {
        background_gradient: Some(radial_gradient(1.0, RadialExtent::ClosestSide)),
        ..Default::default()
    };
    assert_ne!(lin.content_key(), rad.content_key());
}

/// content_key must distinguish two radial gradients whose only
/// difference is the `extent` (`ClosestSide` vs `FarthestCorner`).
/// This is the property that prevents the welcome-vignette
/// stops from collapsing onto the same class as a sun-disc
/// gradient that happens to share radius+center.
#[test]
fn content_key_differentiates_radial_extents() {
    let cs = StyleRules {
        background_gradient: Some(radial_gradient(1.0, RadialExtent::ClosestSide)),
        ..Default::default()
    };
    let fc = StyleRules {
        background_gradient: Some(radial_gradient(1.0, RadialExtent::FarthestCorner)),
        ..Default::default()
    };
    assert_ne!(
        cs.content_key(),
        fc.content_key(),
        "RadialExtent must contribute to content_key — otherwise gradients with \
         identical center/radius but different extents share a CSS class and the \
         wrong one wins on apply",
    );
}

/// content_key for two identical gradients must MATCH (the dedup
/// path relies on this — same content → same minted class).
#[test]
fn content_key_matches_for_identical_gradients() {
    let a = StyleRules {
        background_gradient: Some(radial_gradient(1.5, RadialExtent::FarthestCorner)),
        ..Default::default()
    };
    let b = StyleRules {
        background_gradient: Some(radial_gradient(1.5, RadialExtent::FarthestCorner)),
        ..Default::default()
    };
    assert_eq!(
        a.content_key(),
        b.content_key(),
        "identical gradient shape must collapse to one cached class",
    );
}

/// content_key must distinguish radial gradients with different
/// stop offsets. Important for animations that interpolate stop
/// positions independently of color.
#[test]
fn content_key_differentiates_gradient_stop_offsets() {
    let g_a = Gradient {
        kind: GradientKind::Linear { angle_deg: 45.0 },
        stops: vec![
            GradientStop { offset: 0.0, color: Color("#000".into()).into() },
            GradientStop { offset: 0.5, color: Color("#fff".into()).into() },
        ],
    };
    let g_b = Gradient {
        kind: GradientKind::Linear { angle_deg: 45.0 },
        stops: vec![
            GradientStop { offset: 0.0, color: Color("#000".into()).into() },
            GradientStop { offset: 0.8, color: Color("#fff".into()).into() },
        ],
    };
    let a = StyleRules { background_gradient: Some(g_a), ..Default::default() };
    let b = StyleRules { background_gradient: Some(g_b), ..Default::default() };
    assert_ne!(a.content_key(), b.content_key());
}

// ----- RadialExtent: default + round-trip ---------------------------

/// `RadialExtent::default()` is `ClosestSide`. The agent's
/// report calls this out as the documented default; pinning the
/// constant down here so a future change to the default
/// surfaces explicitly.
#[test]
fn radial_extent_default_is_closest_side() {
    let d: RadialExtent = RadialExtent::default();
    assert_eq!(d, RadialExtent::ClosestSide);
}

/// RadialExtent must round-trip through Clone + Copy + PartialEq
/// — these are the derives the public API depends on.
#[test]
fn radial_extent_clone_and_eq_round_trip() {
    let cs = RadialExtent::ClosestSide;
    let fc = RadialExtent::FarthestCorner;
    // Copy semantics — moving doesn't consume.
    let cs_again = cs;
    let _still_cs = cs;
    assert_eq!(cs, cs_again);
    // Distinct variants compare unequal.
    assert_ne!(cs, fc);
    // Clone is independent of Copy (both must work).
    let fc_cloned = fc.clone();
    assert_eq!(fc, fc_cloned);
}

/// A `Gradient` carrying a non-default `extent` must survive
/// being wrapped in a `Some(StyleRules { background_gradient:
/// Some(...) })` and pulled back out. Catches the "field
/// silently dropped" failure mode at the type-system level for
/// the gradient struct itself.
#[test]
fn radial_extent_round_trips_through_stylerules_field() {
    let g = radial_gradient(1.5, RadialExtent::FarthestCorner);
    let rules = StyleRules {
        background_gradient: Some(g.clone()),
        ..Default::default()
    };
    let back = rules.background_gradient.unwrap();
    match back.kind {
        GradientKind::Radial { extent, .. } => {
            assert_eq!(extent, RadialExtent::FarthestCorner);
        }
        other => panic!("expected Radial, got {:?}", other),
    }
    assert_eq!(back, g);
}

// ----- aspect_ratio: round-trip + key + merge -----------------------

/// `aspect_ratio` round-trips through `merge` (overlay-wins
/// semantics). Same regression class as the gradient bug — if
/// `aspect_ratio` were dropped from `overlay!()`, this fails.
#[test]
fn merge_overlays_aspect_ratio() {
    let base = StyleRules::default();
    let overlay = StyleRules {
        aspect_ratio: Some(1.5),
        ..Default::default()
    };
    let merged = base.merge(&overlay);
    assert_eq!(merged.aspect_ratio, Some(1.5));
}

/// `merge` preserves a base `aspect_ratio` when overlay is empty.
#[test]
fn merge_keeps_aspect_ratio_when_overlay_has_none() {
    let base = StyleRules {
        aspect_ratio: Some(2.0),
        ..Default::default()
    };
    let overlay = StyleRules::default();
    let merged = base.merge(&overlay);
    assert_eq!(merged.aspect_ratio, Some(2.0));
}

/// Overlay's `aspect_ratio` wins over base.
#[test]
fn merge_overlay_aspect_ratio_wins() {
    let base = StyleRules {
        aspect_ratio: Some(1.0),
        ..Default::default()
    };
    let overlay = StyleRules {
        aspect_ratio: Some(16.0 / 9.0),
        ..Default::default()
    };
    let merged = base.merge(&overlay);
    assert_eq!(merged.aspect_ratio, Some(16.0 / 9.0));
}

/// `content_key` distinguishes different aspect ratios — two
/// otherwise-identical rule sets must mint distinct classes.
/// Bench-relevant: a 16:9 video card and a 4:3 video card must
/// not collapse onto the same `.uiX` class.
#[test]
fn content_key_differentiates_aspect_ratios() {
    let a = StyleRules {
        aspect_ratio: Some(16.0 / 9.0),
        ..Default::default()
    };
    let b = StyleRules {
        aspect_ratio: Some(4.0 / 3.0),
        ..Default::default()
    };
    assert_ne!(
        a.content_key(),
        b.content_key(),
        "content_key must include aspect_ratio so different ratios mint different classes",
    );
}

/// content_key for the same aspect ratio collapses (dedup
/// invariant).
#[test]
fn content_key_matches_for_same_aspect_ratio() {
    let a = StyleRules {
        aspect_ratio: Some(1.5),
        ..Default::default()
    };
    let b = StyleRules {
        aspect_ratio: Some(1.5),
        ..Default::default()
    };
    assert_eq!(a.content_key(), b.content_key());
}

/// content_key distinguishes Some(ratio) from None — the
/// "ratio of None" path is its own bucket.
#[test]
fn content_key_differentiates_some_aspect_ratio_from_none() {
    let with_ratio = StyleRules {
        aspect_ratio: Some(1.0),
        ..Default::default()
    };
    let without = StyleRules::default();
    assert_ne!(with_ratio.content_key(), without.content_key());
}

// --- cached_stylesheet (shared per-sheet registry) ---------------
//
// These exercise the one shared registry the `stylesheet!` macro
// caches into, instead of a `thread_local!` per sheet. The bug
// being prevented is Android bionic exhausting its 128 pthread TLS
// keys when a binary links 70+ stylesheets (each per-sheet
// `thread_local!` burns a key → abort in `LazyKey::lazy_init` at mount). Key
// exhaustion isn't reproducible on a host with a large key table, so
// the closest reachable coverage is the registry's behavioral
// contract: same key → same `Rc` (caching identity preserved),
// distinct keys → distinct sheets, and reentrancy safety (a build
// closure that itself caches another sheet must not double-borrow).

fn empty_sheet() -> Rc<StyleSheet> {
    Rc::new(StyleSheet::new(|_vs| StyleRules::default()))
}

#[test]
fn cached_stylesheet_same_key_returns_same_rc() {
    static K: u8 = 0;
    let key = &K as *const u8 as usize;
    let mut built = 0;
    let a = cached_stylesheet(key, || {
        built += 1;
        empty_sheet()
    });
    let b = cached_stylesheet(key, || {
        built += 1;
        empty_sheet()
    });
    // Built exactly once; both calls hand back the same allocation.
    assert_eq!(built, 1, "build closure must run only on first call");
    assert!(Rc::ptr_eq(&a, &b), "same key must return the cached Rc");
}

#[test]
fn cached_stylesheet_distinct_keys_are_independent() {
    static K1: u8 = 0;
    static K2: u8 = 0;
    let a = cached_stylesheet(&K1 as *const u8 as usize, empty_sheet);
    let b = cached_stylesheet(&K2 as *const u8 as usize, empty_sheet);
    assert!(!Rc::ptr_eq(&a, &b), "distinct keys must not collide");
}

#[test]
fn cached_stylesheet_reentrant_build_does_not_double_borrow() {
    // A sheet whose construction references another `*_style()` (a
    // nested sheet) caches the inner one mid-build. The outer build
    // must hold no borrow of the registry while it runs.
    static OUTER: u8 = 0;
    static INNER: u8 = 0;
    let outer = cached_stylesheet(&OUTER as *const u8 as usize, || {
        let _inner = cached_stylesheet(&INNER as *const u8 as usize, empty_sheet);
        empty_sheet()
    });
    // Both entries are now resident and resolve to themselves.
    let outer_again = cached_stylesheet(&OUTER as *const u8 as usize, empty_sheet);
    assert!(Rc::ptr_eq(&outer, &outer_again));
}


/// Every `StyleRules` field `Some`, each with a value DISTINCT from every
/// other same-typed field. It guards the hand-written `Clone` (outlined
/// for wasm size — see the impl): a copy-paste slip that clones field A
/// into slot B fails the `PartialEq` rather than shipping silently. And it
/// guards `content_key`'s labels. No `..Default::default()` on purpose: a
/// new field must be added to this literal (and to the manual impl) or
/// this fails to compile.
fn fully_populated_rules() -> StyleRules {
    StyleRules {
        background: Some(Tokenized::Literal(Color("#c0".into()))),
        color: Some(Tokenized::token("tok-c1", Color("#f1".into()))),
        caret_color: Some(Tokenized::Literal(Color("#c2".into()))),
        border_top_color: Some(Tokenized::token("tok-c3", Color("#f3".into()))),
        border_right_color: Some(Tokenized::Literal(Color("#c4".into()))),
        border_bottom_color: Some(Tokenized::token("tok-c5", Color("#f5".into()))),
        border_left_color: Some(Tokenized::Literal(Color("#c6".into()))),
        font_size: Some(Tokenized::Literal(Length::Px(100.0))),
        gap: Some(Tokenized::token("tok-l1", Length::Percent(1.0))),
        row_gap: Some(Tokenized::Literal(Length::Px(102.0))),
        column_gap: Some(Tokenized::token("tok-l3", Length::Percent(3.0))),
        flex_basis: Some(Tokenized::Literal(Length::Px(104.0))),
        width: Some(Tokenized::token("tok-l5", Length::Percent(5.0))),
        height: Some(Tokenized::Literal(Length::Px(106.0))),
        min_width: Some(Tokenized::token("tok-l7", Length::Percent(7.0))),
        min_height: Some(Tokenized::Literal(Length::Px(108.0))),
        max_width: Some(Tokenized::token("tok-l9", Length::Percent(9.0))),
        max_height: Some(Tokenized::Literal(Length::Px(110.0))),
        padding_top: Some(Tokenized::token("tok-l11", Length::Percent(11.0))),
        padding_right: Some(Tokenized::Literal(Length::Px(112.0))),
        padding_bottom: Some(Tokenized::token("tok-l13", Length::Percent(13.0))),
        padding_left: Some(Tokenized::Literal(Length::Px(114.0))),
        margin_top: Some(Tokenized::token("tok-l15", Length::Percent(15.0))),
        margin_right: Some(Tokenized::Literal(Length::Px(116.0))),
        margin_bottom: Some(Tokenized::token("tok-l17", Length::Percent(17.0))),
        margin_left: Some(Tokenized::Literal(Length::Px(118.0))),
        border_top_left_radius: Some(Tokenized::token("tok-l19", Length::Percent(19.0))),
        border_top_right_radius: Some(Tokenized::Literal(Length::Px(120.0))),
        border_bottom_left_radius: Some(Tokenized::token("tok-l21", Length::Percent(21.0))),
        border_bottom_right_radius: Some(Tokenized::Literal(Length::Px(122.0))),
        top: Some(Tokenized::token("tok-l23", Length::Percent(23.0))),
        right: Some(Tokenized::Literal(Length::Px(124.0))),
        bottom: Some(Tokenized::token("tok-l25", Length::Percent(25.0))),
        left: Some(Tokenized::Literal(Length::Px(126.0))),
        flex_grow: Some(Tokenized::Literal(300.0)),
        flex_shrink: Some(Tokenized::Literal(301.0)),
        border_top_width: Some(Tokenized::Literal(302.0)),
        border_right_width: Some(Tokenized::Literal(303.0)),
        border_bottom_width: Some(Tokenized::Literal(304.0)),
        border_left_width: Some(Tokenized::Literal(305.0)),
        line_height: Some(Tokenized::Literal(306.0)),
        letter_spacing: Some(Tokenized::Literal(307.0)),
        font_scale: Some(crate::text_scale::FontScale::Max(1.25)),
        opacity: Some(Tokenized::Literal(308.0)),
        background_transition: Some(Transition::new(500, Easing::EaseOut)),
        color_transition: Some(Transition::new(510, Easing::EaseOut)),
        caret_color_transition: Some(Transition::new(520, Easing::EaseOut)),
        opacity_transition: Some(Transition::new(530, Easing::EaseOut)),
        transform_transition: Some(Transition::new(540, Easing::EaseOut)),
        width_transition: Some(Transition::new(550, Easing::EaseOut)),
        height_transition: Some(Transition::new(560, Easing::EaseOut)),
        max_width_transition: Some(Transition::new(570, Easing::EaseOut)),
        max_height_transition: Some(Transition::new(580, Easing::EaseOut)),
        min_width_transition: Some(Transition::new(590, Easing::EaseOut)),
        min_height_transition: Some(Transition::new(600, Easing::EaseOut)),
        top_transition: Some(Transition::new(610, Easing::EaseOut)),
        right_transition: Some(Transition::new(620, Easing::EaseOut)),
        bottom_transition: Some(Transition::new(630, Easing::EaseOut)),
        left_transition: Some(Transition::new(640, Easing::EaseOut)),
        padding_top_transition: Some(Transition::new(650, Easing::EaseOut)),
        padding_right_transition: Some(Transition::new(660, Easing::EaseOut)),
        padding_bottom_transition: Some(Transition::new(670, Easing::EaseOut)),
        padding_left_transition: Some(Transition::new(680, Easing::EaseOut)),
        margin_top_transition: Some(Transition::new(690, Easing::EaseOut)),
        margin_right_transition: Some(Transition::new(700, Easing::EaseOut)),
        margin_bottom_transition: Some(Transition::new(710, Easing::EaseOut)),
        margin_left_transition: Some(Transition::new(720, Easing::EaseOut)),
        border_top_left_radius_transition: Some(Transition::new(730, Easing::EaseOut)),
        border_top_right_radius_transition: Some(Transition::new(740, Easing::EaseOut)),
        border_bottom_left_radius_transition: Some(Transition::new(750, Easing::EaseOut)),
        border_bottom_right_radius_transition: Some(Transition::new(760, Easing::EaseOut)),
        border_top_width_transition: Some(Transition::new(770, Easing::EaseOut)),
        border_right_width_transition: Some(Transition::new(780, Easing::EaseOut)),
        border_bottom_width_transition: Some(Transition::new(790, Easing::EaseOut)),
        border_left_width_transition: Some(Transition::new(800, Easing::EaseOut)),
        border_top_color_transition: Some(Transition::new(810, Easing::EaseOut)),
        border_right_color_transition: Some(Transition::new(820, Easing::EaseOut)),
        border_bottom_color_transition: Some(Transition::new(830, Easing::EaseOut)),
        border_left_color_transition: Some(Transition::new(840, Easing::EaseOut)),
        shadow_transition: Some(Transition::new(850, Easing::EaseOut)),
        display: Some(DisplayKind::Grid),
        grid_template_columns: Some(vec![TrackSize::Fr(2.0), TrackSize::Px(40.0)]),
        // Distinct variants per axis so a crossed grid_row/grid_column
        // clone fails the equality check.
        grid_row: Some(GridPlacement::Line(3)),
        grid_column: Some(GridPlacement::Lines(1, -1)),
        flex_direction: Some(FlexDirection::RowReverse),
        flex_wrap: Some(FlexWrap::Wrap),
        justify_content: Some(JustifyContent::SpaceEvenly),
        align_items: Some(AlignItems::Baseline),
        align_content: Some(AlignContent::SpaceBetween),
        align_self: Some(AlignSelf::FlexEnd),
        aspect_ratio: Some(0.5625),
        position: Some(Position::Absolute),
        font_family: Some(FontFamily::System("Test Sans".into())),
        font_weight: Some(FontWeight::Black),
        font_style: Some(FontStyle::Italic),
        text_align: Some(TextAlign::Justify),
        underline: Some(true),
        strikethrough: Some(false),
        text_transform: Some(TextTransform::Lowercase),
        max_lines: Some(7),
        overflow: Some(Overflow::Hidden),
        overscroll_behavior: Some(crate::OverscrollBehavior::Contain),
        scrollbar: Some(crate::ScrollbarVisibility::Hidden),
        object_fit: Some(ObjectFit::Cover),
        object_position: Some(ObjectPosition::BottomLeft),
        shadow: Some(Shadow { x: 1.0, y: 2.0, blur: 3.0, color: Color("#s".into()).into() }),
        text_shadow: Some(Shadow { x: 4.0, y: 5.0, blur: 6.0, color: Color("#ts".into()).into() }),
        background_gradient: Some(Gradient {
            kind: GradientKind::Radial { center: (0.1, 0.9), radius: 1.25, extent: RadialExtent::FarthestCorner },
            stops: vec![GradientStop { offset: 0.0, color: Color("#g0".into()).into() },
                        GradientStop { offset: 1.0, color: Color("#g1".into()).into() }],
        }),
        transform: Some(vec![Transform::TranslateX(Length::Px(9.0)), Transform::Rotate(30.0)]),
        transform_origin: Some((Length::Px(3.0), Length::Percent(60.0))),
        cursor: Some(Cursor::Help),
        user_select: Some(UserSelect::Text),
        pointer_events: Some(PointerEvents::None),
        hit_slop_top: Some(Length::Px(1.5).into()),
        hit_slop_right: Some(Length::Px(2.5).into()),
        hit_slop_bottom: Some(Length::Px(3.5).into()),
        hit_slop_left: Some(Length::Px(4.5).into()),
        min_hit_size: Some(Length::Px(5.5).into()),
        border_style: Some(BorderStyle::Dotted),
        z_index: Some(9),
    }
}

#[test]
fn clone_round_trips_a_fully_populated_struct() {
    let rules = fully_populated_rules();
    assert_eq!(rules.clone(), rules);
}

#[test]
fn regression_flex_wrap_and_font_weight_never_share_a_content_key() {
    // Both wrote the label `fw`, and `FlexWrap::Wrap` and
    // `FontWeight::ExtraLight` both encode as 1: the two rules minted one
    // class, so an element could render the other's CSS.
    let wrap = StyleRules { flex_wrap: Some(FlexWrap::Wrap), ..Default::default() };
    let light = StyleRules { font_weight: Some(FontWeight::ExtraLight), ..Default::default() };
    assert_ne!(wrap.content_key(), light.content_key());
    let margin = StyleRules { margin_left: Some(Length::Px(1.0).into()), ..Default::default() };
    let lines = StyleRules { max_lines: Some(1), ..Default::default() };
    assert_ne!(margin.content_key(), lines.content_key());
}

/// With every field set, `content_key` writes one `label=value;` segment
/// per field, and no two segments share a label. A label reused by two
/// properties (`fw` for `flex_wrap` and `font_weight`, `bg`, `ml` and
/// `tsh` too) lets different rules collide whenever their values encode
/// alike. A field the key forgets fails the count: two rules differing
/// only in it would mint one class.
#[test]
fn content_key_writes_every_field_under_its_own_label() {
    let fields;
    macro_rules! count_fields {
        ([$($p:ident),* $(,)?] [$($t:ident),* $(,)?]) => {
            fields = [$(stringify!($p),)* $(stringify!($t),)*].len()
        };
    }
    with_style_rule_fields!(count_fields);
    let key = fully_populated_rules().content_key();
    let labels: Vec<&str> = key
        .split(';')
        .filter(|segment| !segment.is_empty())
        .map(|segment| segment.split_once('=').map_or(segment, |(label, _)| label))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let repeated: Vec<&str> = labels.iter().copied().filter(|label| !seen.insert(*label)).collect();
    assert!(repeated.is_empty(), "labels used twice: {repeated:?} in {key}");
    assert_eq!(labels.len(), fields, "one segment per field: {labels:?}");
}

// --- Cross-axis merge precedence ---------------------------------------

/// Axes that set the SAME property merge in alphabetical axis-name order,
/// NOT declaration order — `StyleSheet::variants` is a `BTreeMap`.
///
/// This surfaced converting idea-ui's `Card` intent tint from a computed
/// layer to a `tone` axis: the tint vanished, because Card's `variant` axis
/// also sets `background` and `"tone" < "variant"`. Declaring `tone` last
/// changed nothing. A sheet that needs a specific winner must either fold
/// the axes into one (Badge/Tag/Alert key a single `appearance` axis as
/// `{tone}_{variant}`) or use a later resolution step.
#[test]
fn axis_merge_precedence_is_alphabetical_not_declaration_order() {
    let red = || Color("#ff0000".into());
    let blue = || Color("#0000ff".into());

    // Declare `variant` FIRST and `tone` SECOND. If precedence followed
    // declaration order, `tone` (declared later) would win.
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .variant("variant", "flat", move |_vs| StyleRules {
            background: Some(Tokenized::Literal(red())),
            ..Default::default()
        })
        .variant("tone", "danger", move |_vs| StyleRules {
            background: Some(Tokenized::Literal(blue())),
            ..Default::default()
        });

    let vs = VariantSet::new().with("variant", "flat").with("tone", "danger");
    let resolved = sheet.resolve(&vs);

    // "variant" sorts after "tone", so the variant arm wins.
    assert_eq!(
        resolved.background,
        Some(Tokenized::Literal(red())),
        "alphabetically-later axis name must win a same-property conflict"
    );
}

/// A STATE arm beats an ordinary axis that sets the same property,
/// whatever the two axes are called.
///
/// States reach `resolve` as reserved `__state_*` axes — the
/// event-driven backends fold the active bits into the variant set and
/// resolve normally. Merged in one alphabetical pass with everything
/// else they could never win: `_` sorts before every lowercase letter,
/// so the state arm merged FIRST and the next axis painted over it.
///
/// That is not a naming accident to work around, it is a wrong answer.
/// A state is an overlay: `pressed` means "on top of however this node
/// currently looks", and a sheet whose ordinary axis happens to set the
/// same property is the normal case, not a corner. `resolve` therefore
/// walks ordinary axes first and states second.
///
/// Found in CrewForge: a list row declaring
/// `state pressed { background }` next to a `form` axis that also sets
/// `background` rendered identically pressed and at rest. The press
/// recognizer fired and the bit flipped — the merge threw the result
/// away. Every `state` arm in every sheet had the same hole under it;
/// the ones that worked did so by setting `opacity`, which no variant
/// happened to touch.
#[test]
fn a_state_arm_beats_an_ordinary_axis_on_the_same_property() {
    let red = || Color("#ff0000".into());
    let blue = || Color("#0000ff".into());

    // `form` sorts AFTER `__state_pressed`, so a single alphabetical
    // pass hands this to `form` — which is the bug.
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .variant("form", "cards", move |_vs| StyleRules {
            background: Some(Tokenized::Literal(red())),
            ..Default::default()
        })
        .variant("__state_pressed", "on", move |_vs| StyleRules {
            background: Some(Tokenized::Literal(blue())),
            ..Default::default()
        });

    let at_rest = sheet.resolve(&VariantSet::new().with("form", "cards"));
    assert_eq!(
        at_rest.background,
        Some(Tokenized::Literal(red())),
        "unpressed, the ordinary axis still owns the property"
    );

    let pressed = sheet
        .resolve(&VariantSet::new().with("form", "cards").with("__state_pressed", "on"));
    assert_eq!(
        pressed.background,
        Some(Tokenized::Literal(blue())),
        "a state overlay must win the property it states, or every \
         `state` arm on a sheet with a same-property axis is dead"
    );
}

/// Sheet shaped like idea-ui's `SelectTrigger`: hover recolors the
/// border, focus paints the ring, and `disabled` only DIMS — it never
/// touches `border_color`. States are declared in idea-ui's usual order.
fn select_trigger_like_sheet() -> StyleSheet {
    let border = |c: &str| StyleRules {
        border_left_color: Some(Tokenized::Literal(Color(c.into()))),
        ..Default::default()
    };
    StyleSheet::new(move |_vs: &VariantSet| StyleRules {
        opacity: Some(Tokenized::Literal(1.0)),
        ..border("#rest00")
    })
    .variant("__state_hovered", "on", move |_vs| StyleRules {
        opacity: Some(Tokenized::Literal(0.92)),
        ..border("#hover0")
    })
    .variant("__state_pressed", "on", move |_vs| StyleRules {
        opacity: Some(Tokenized::Literal(0.85)),
        ..Default::default()
    })
    .variant("__state_focused", "on", move |_vs| border("#focus0"))
    .variant("__state_disabled", "on", |_vs| StyleRules {
        opacity: Some(Tokenized::Literal(0.55)),
        ..Default::default()
    })
}

fn border_of(r: &StyleRules) -> Option<String> {
    r.border_left_color.as_ref().map(|c| c.value().0.clone())
}

/// Bug: idea-ui `Select(disabled = true)` still showed its hover border
/// under the pointer. The native resolver merged state overlays in
/// `BTreeMap` (alphabetical) order — `__state_disabled` < `__state_focused`
/// < `__state_hovered` < `__state_pressed` — so `hovered` beat `disabled`
/// (a disabled Button hovered at 0.92 opacity instead of its 0.45 dim),
/// and nothing at all stopped a hover block that sets a property the
/// disabled block never touches (SelectTrigger's `border_color`).
///
/// Contract (`StateBits::PRECEDENCE`): while `disabled` is on, the
/// interaction states (hovered / pressed / focused) do not take part in
/// resolution at all.
#[test]
fn regression_disabled_state_overrides_hovered() {
    let sheet = select_trigger_like_sheet();
    let vs = |states: &[&str]| {
        states.iter().fold(VariantSet::new(), |vs, s| vs.with(*s, "on"))
    };

    let hovered = sheet.resolve(&vs(&["__state_hovered"]));
    assert_eq!(border_of(&hovered).as_deref(), Some("#hover0"), "control: hover paints its border");

    for interaction in [
        &["__state_hovered"][..],
        &["__state_pressed"][..],
        &["__state_focused"][..],
        &["__state_hovered", "__state_pressed", "__state_focused"][..],
    ] {
        let mut on = interaction.to_vec();
        on.push("__state_disabled");
        let r = sheet.resolve(&vs(&on));
        assert_eq!(
            border_of(&r).as_deref(),
            Some("#rest00"),
            "{interaction:?} + disabled must show NO interaction paint"
        );
        assert_eq!(r.opacity, Some(Tokenized::Literal(0.55)), "{interaction:?} + disabled keeps the disabled dim");
    }
}

/// A compound naming an interaction state is suppressed by `disabled` too
/// — the suppression happens on the variant set, before any block or
/// compound is matched.
#[test]
fn regression_disabled_suppresses_interaction_compounds() {
    let sheet = select_trigger_like_sheet().compound(
        vec![("__state_hovered", "on"), ("size", "lg")],
        |_vs| StyleRules {
            border_left_color: Some(Tokenized::Literal(Color("#cmpnd0".into()))),
            ..Default::default()
        },
    );
    let base = VariantSet::new().with("size", "lg").with("__state_hovered", "on");
    assert_eq!(border_of(&sheet.resolve(&base)).as_deref(), Some("#cmpnd0"), "control");
    let disabled = base.with("__state_disabled", "on");
    assert_eq!(border_of(&sheet.resolve(&disabled)).as_deref(), Some("#rest00"));
}

/// The interaction states layer hovered < focused < pressed
/// (`StateBits::PRECEDENCE`, CSS's LVHFA order), whatever order the sheet
/// declares them in. They used to merge alphabetically on native
/// (focused < hovered, so hovering a focused Select hid its focus ring)
/// and in declaration order on web.
#[test]
fn state_overlays_layer_in_precedence_order_not_declaration_order() {
    let border = |c: &'static str| {
        move |_vs: &VariantSet| StyleRules {
            border_left_color: Some(Tokenized::Literal(Color(c.into()))),
            ..Default::default()
        }
    };
    // Reverse of precedence, so neither declaration nor alphabetical
    // order can produce the right answer.
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .variant("__state_pressed", "on", border("#press0"))
        .variant("__state_focused", "on", border("#focus0"))
        .variant("__state_hovered", "on", border("#hover0"));
    let order: Vec<crate::StateBits> = sheet.state_axes().iter().map(|(b, _)| *b).collect();
    assert_eq!(order, crate::StateBits::PRECEDENCE[..3].to_vec(), "state_axes() is precedence-sorted");

    let r = |on: &[&str]| {
        let vs = on.iter().fold(VariantSet::new(), |vs, s| vs.with(*s, "on"));
        border_of(&sheet.resolve(&vs))
    };
    assert_eq!(r(&["__state_hovered", "__state_focused"]).as_deref(), Some("#focus0"), "focus beats hover");
    assert_eq!(r(&["__state_hovered", "__state_pressed"]).as_deref(), Some("#press0"), "press beats hover");
    assert_eq!(r(&["__state_focused", "__state_pressed"]).as_deref(), Some("#press0"), "press beats focus");
}

/// The third option the note above calls "a later resolution step": a
/// COMPOUND. `resolve` layers compounds after every per-axis overlay, so a
/// compound beats the alphabetically-later axis without anyone having to
/// rename anything or fold two axes into one.
///
/// This is not hypothetical. idea-ui's frozen table columns went
/// transparent exactly here: `TableBodyCell`'s `pinned` arms set an opaque
/// background, `row_hovered`'s resting arm started stating `transparent`,
/// and `"pinned" < "row_hovered"` — so the columns scrolling underneath a
/// frozen one showed straight through it.
#[test]
fn a_compound_beats_alphabetical_axis_order() {
    let red = || Color("#ff0000".into());
    let blue = || Color("#0000ff".into());
    let green = || Color("#00ff00".into());

    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .variant("pinned", "left", move |_vs| StyleRules {
            background: Some(Tokenized::Literal(red())),
            ..Default::default()
        })
        // Sorts after "pinned", so on its own this wins.
        .variant("row_hovered", "off", move |_vs| StyleRules {
            background: Some(Tokenized::Literal(blue())),
            ..Default::default()
        })
        .compound(vec![("pinned", "left"), ("row_hovered", "off")], move |_vs| {
            StyleRules {
                background: Some(Tokenized::Literal(green())),
                ..Default::default()
            }
        });

    let vs = VariantSet::new().with("pinned", "left").with("row_hovered", "off");
    assert_eq!(
        sheet.resolve(&vs).background,
        Some(Tokenized::Literal(green())),
        "a compound must beat every per-axis overlay, whatever the axis names sort like"
    );

    // And it fires ONLY on the full combination — one axis off the
    // condition and the ordinary alphabetical winner is back.
    let partial = VariantSet::new().with("pinned", "left").with("row_hovered", "on");
    assert_eq!(
        sheet.resolve(&partial).background,
        Some(Tokenized::Literal(red())),
        "an unmatched compound must not layer; `row_hovered=on` declares no \
         background, so the pinned arm is the only one left"
    );
}

/// The companion half: rename the winning axis so it sorts EARLIER and the
/// other side wins. Pins that the ordering really is by name — nothing
/// about `tone`/`variant` specifically.
#[test]
fn renaming_an_axis_flips_cross_axis_precedence() {
    let red = || Color("#ff0000".into());
    let blue = || Color("#0000ff".into());

    // Same two arms, but the surface axis is now named "a_surface", which
    // sorts BEFORE "tone".
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .variant("a_surface", "flat", move |_vs| StyleRules {
            background: Some(Tokenized::Literal(red())),
            ..Default::default()
        })
        .variant("tone", "danger", move |_vs| StyleRules {
            background: Some(Tokenized::Literal(blue())),
            ..Default::default()
        });

    let vs = VariantSet::new().with("a_surface", "flat").with("tone", "danger");
    assert_eq!(
        sheet.resolve(&vs).background,
        Some(Tokenized::Literal(blue())),
        "with the surface axis renamed to sort first, the tone arm must win"
    );
}

/// A computed layer resolves AFTER every axis, which is the escape hatch a
/// sheet uses when a rule must beat an axis it can't outrank by name. This
/// is why idea-ui's `Card` tint stayed a computed layer.
#[test]
fn computed_layer_beats_every_axis_regardless_of_name() {
    let red = || Color("#ff0000".into());
    let green = || Color("#00ff00".into());

    let sheet = Rc::new(
        StyleSheet::new(|_vs: &VariantSet| StyleRules::default()).variant(
            "zzz_last_axis",
            "on",
            move |_vs| StyleRules {
                background: Some(Tokenized::Literal(red())),
                ..Default::default()
            },
        ),
    );

    let app = StyleApplication::new(sheet)
        .with("zzz_last_axis", "on")
        .with_computed("tint", move || StyleRules {
            background: Some(Tokenized::Literal(green())),
            ..Default::default()
        });

    assert_eq!(
        crate::resolve_style(&app).background,
        Some(Tokenized::Literal(green())),
        "the computed layer must beat even the alphabetically-last axis"
    );
}

// --- The inline layer -------------------------------------------------

fn inline_sheet() -> Rc<StyleSheet> {
    Rc::new(
        StyleSheet::new(|_vs: &VariantSet| StyleRules {
            background: Some(Tokenized::Literal(Color("#111111".into()))),
            ..Default::default()
        })
        .variant("gap", "md", |_vs| StyleRules::default())
        .variant_default("gap", "md"),
    )
    .clone()
}

/// The inline layer resolves LAST — after overrides — matching CSS, where
/// an inline `style` attribute beats any class rule.
#[test]
fn inline_layer_resolves_after_overrides() {
    let app = StyleApplication::new(inline_sheet())
        .with_overrides(StyleRules {
            background: Some(Tokenized::Literal(Color("#222222".into()))),
            ..Default::default()
        })
        .with_inline(StyleRules {
            background: Some(Tokenized::Literal(Color("#333333".into()))),
            ..Default::default()
        });
    assert_eq!(
        crate::resolve_style(&app).background,
        Some(Tokenized::Literal(Color("#333333".into()))),
        "inline must beat overrides"
    );
}

/// THE reason this layer exists: two applications differing ONLY in their
/// inline rules share one resolution-cache entry.
///
/// A `with_computed` layer keyed on the value, or an `override_*` carrying
/// it, puts the value in `ResolutionKey` — so a slider thumb keyed on its
/// pixel position mints an entry, and on web a CSS class, per pixel
/// dragged. Cache identity is pointer-compared here: same `Rc` means the
/// second resolve hit the memo rather than re-resolving.
#[test]
fn inline_layer_is_not_part_of_the_cache_identity() {
    let sheet = inline_sheet();
    let a = StyleApplication::new(sheet.clone()).with_inline(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(10.0))),
        ..Default::default()
    });
    let b = StyleApplication::new(sheet.clone()).with_inline(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(9999.0))),
        ..Default::default()
    });

    // Different inline values reach the node...
    assert_eq!(
        crate::resolve_style(&a).width,
        Some(Tokenized::Literal(Length::Px(10.0)))
    );
    assert_eq!(
        crate::resolve_style(&b).width,
        Some(Tokenized::Literal(Length::Px(9999.0)))
    );

    // ...while the CACHED half is one shared entry. Compare against a
    // third application with no inline layer at all: it must be the very
    // same `Rc` the other two were built from.
    let plain = StyleApplication::new(sheet);
    let first = crate::resolve_style(&plain);
    let second = crate::resolve_style(&plain);
    assert!(
        Rc::ptr_eq(&first, &second),
        "the cached half must memoize"
    );
    assert_eq!(
        first.background,
        Some(Tokenized::Literal(Color("#111111".into()))),
        "and it must be the sheet's own resolution"
    );
}

/// An inline layer does NOT disqualify preminting — unlike `overrides` and
/// `computed`, which do. The classes still ship from the dump; the inline
/// values ride the node.
#[test]
fn inline_layer_does_not_disqualify_preminting() {
    let sheet = Rc::new(
        StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
            .variant("gap", "md", |_vs| StyleRules::default())
            .variant_default("gap", "md"),
    );
    let sheet = StyleSheet::premint_as(
        Rc::try_unwrap(sheet).unwrap_or_else(|_| panic!("sole owner")),
        "test.inline.v1",
    );

    let plain = StyleApplication::new(sheet.clone());
    let with_inline = StyleApplication::new(sheet.clone()).with_inline(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(42.0))),
        ..Default::default()
    });
    assert_eq!(
        plain.preminted_class_list(),
        with_inline.preminted_class_list(),
        "an inline layer must not change — or block — the class list"
    );
    assert!(with_inline.preminted_class_list().is_some());

    // Overrides and computed layers still DO disqualify.
    let with_override = StyleApplication::new(sheet.clone()).with_overrides(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(42.0))),
        ..Default::default()
    });
    assert!(with_override.preminted_class_list().is_none());
    let with_computed =
        StyleApplication::new(sheet).with_computed("k", || StyleRules::default());
    assert!(with_computed.preminted_class_list().is_none());
}

/// `with_inline_merged` layers onto the inline layer instead of replacing
/// it: a later field wins, an untouched one survives, and the application
/// stays premintable.
#[test]
fn inline_merged_layers_over_the_existing_inline_rules() {
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let app = StyleApplication::new(inline_sheet())
        .with_inline(StyleRules { width: px(100.0), left: px(10.0), ..Default::default() })
        .with_inline_merged(StyleRules { left: px(54.0), ..Default::default() })
        .with_inline_merged(StyleRules { padding_left: px(28.0), ..Default::default() });
    let inline = app.inline().expect("an inline layer");
    assert_eq!(inline.width, px(100.0), "an untouched field survives");
    assert_eq!(inline.left, px(54.0), "a later field wins");
    assert_eq!(inline.padding_left, px(28.0));
    let first = StyleApplication::new(inline_sheet())
        .with_inline_merged(StyleRules { width: px(5.0), ..Default::default() });
    assert_eq!(first.inline().map(|r| r.width.clone()), Some(px(5.0)), "merging onto none sets it");
}

/// A `r#static` sheet auto-premints: its class derives from the rules'
/// CONTENT KEY, so the dump binary and the shipped bundle agree on the
/// name with no hand-written `premint_as` identity ("extract the CSS
/// from the build — that simple"). Content-equal sheets share a class;
/// layer-adding mutators retract the auto class (its CSS would miss the
/// added layer); an explicit identity replaces it.
#[test]
fn static_sheets_auto_premint_by_content_key() {
    let rules = || StyleRules {
        flex_grow: Some(Tokenized::Literal(1.0)),
        min_height: Some(Tokenized::Literal(Length::Px(0.0))),
        ..Default::default()
    };
    let other_rules = StyleRules {
        width: Some(Tokenized::Literal(Length::Px(7.0))),
        ..Default::default()
    };

    let a = StyleSheet::r#static(rules());
    let b = StyleSheet::r#static(rules());
    let c = StyleSheet::r#static(other_rules);
    let a_class = a.premint_class().expect("static sheets carry an auto class").to_string();
    assert!(a_class.starts_with("iy-"), "auto class uses the shared premint namespace");
    assert_eq!(
        Some(a_class.as_str()),
        b.premint_class(),
        "content-equal static sheets derive the SAME class"
    );
    assert_ne!(a.premint_class(), c.premint_class(), "different content, different class");

    // A bare application of a static sheet premints with no ceremony.
    assert_eq!(
        StyleApplication::new(Rc::new(a)).preminted_class_list().as_deref(),
        Some(a_class.as_str())
    );

    // Layer-adding mutators RETRACT the auto class: its CSS names only
    // the base rules, so stamping it after a variant/default/compound
    // was added would drop that layer on premint builds.
    let grown = StyleSheet::r#static(rules()).variant("axis", "on", |_| StyleRules::default());
    assert_eq!(grown.premint_class(), None, "variant() retracts the auto class");
    let defaulted = StyleSheet::r#static(rules()).variant_default("axis", "on");
    assert_eq!(defaulted.premint_class(), None, "variant_default() retracts the auto class");
    let compounded = StyleSheet::r#static(rules())
        .compound(vec![("axis", "on")], |_| StyleRules::default());
    assert_eq!(compounded.premint_class(), None, "compound() retracts the auto class");

    // An explicit identity replaces the auto class (stable names for
    // parameterized sheets like per-px icon sizes).
    let named = StyleSheet::r#static(rules()).premint_as("test.v1.named");
    assert_eq!(
        named.premint_class(),
        Some(crate::premint_class_name("test.v1.named")).as_deref(),
        "premint_as replaces the auto class with the identity-derived one"
    );
}

/// The MINTED-CLASS GUARD: `preminted_attach_class_list` (what every
/// attach path consults) vetoes a premint whose base class is absent
/// from the installed minted set — the shipped CSS has no rule for it,
/// so stamping it would render the node silently unstyled. Disarmed
/// (no set installed) it assumes minted, the pre-guard behavior; the
/// raw `preminted_class_list` is never gated (the dump generates FROM
/// it). Thread-locals are per-test-thread, so arming the set here
/// cannot leak into other tests.
#[test]
fn minted_class_guard_gates_the_attach_class_list() {
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .premint_as("test.guard.v1");
    let base = sheet.premint_class().expect("sheet premints").to_string();
    let app = StyleApplication::new(sheet);

    assert!(
        app.preminted_attach_class_list().is_some(),
        "disarmed guard assumes classes are minted"
    );

    crate::install_minted_classes(["iy-someotherclass".to_string()]);
    assert_eq!(
        app.preminted_attach_class_list(),
        None,
        "armed set WITHOUT the class vetoes the premint attach"
    );
    assert!(
        app.preminted_class_list().is_some(),
        "the raw class list stays available — the dump generates from it"
    );

    crate::install_minted_classes([base]);
    assert!(
        app.preminted_attach_class_list().is_some(),
        "armed set WITH the class lets the premint attach through"
    );
}

/// The guard veto WARNS, once per base class. Under plain `--premint`
/// the engine fallback makes an uncrawled sheet invisible (it renders
/// correctly), while `--premint-only` PANICS on the same condition —
/// so without a dev-time signal the bug class ships silently and
/// detonates in po (the Modal/Popover/Toast/AppShell sequence). The
/// warning is that signal. Once per class: the veto fires on every
/// evaluation of a reactive style, and a per-frame warn would bury the
/// console.
#[test]
fn regression_minted_class_veto_warns_once_per_class() {
    let sheet = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .premint_as("test.guard.warn.v1");
    let app = StyleApplication::new(sheet);

    crate::install_minted_classes(["iy-someotherclass".to_string()]);
    let before = crate::style::__unminted_class_warn_count();
    assert_eq!(app.preminted_attach_class_list(), None);
    assert_eq!(
        crate::style::__unminted_class_warn_count(),
        before + 1,
        "first veto for a class warns"
    );
    assert_eq!(app.preminted_attach_class_list(), None);
    assert_eq!(
        crate::style::__unminted_class_warn_count(),
        before + 1,
        "repeat vetoes for the same class stay silent"
    );

    let other = StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
        .premint_as("test.guard.warn.v2");
    assert_eq!(StyleApplication::new(other).preminted_attach_class_list(), None);
    assert_eq!(
        crate::style::__unminted_class_warn_count(),
        before + 2,
        "a different class warns on its own first veto"
    );
}

/// The text scanner feeds the SSR/SSG server's guard from `premint.css`
/// on disk — it must find every `iy-*` class the web backend's JS
/// stylesheet scan would, wherever the selector sits.
#[test]
fn scan_minted_classes_finds_classes_in_media_and_where_wrapped_selectors() {
    let css = "\
        .iy-aaa111 { color: #111 }\n\
        @media (min-width: 900px) { .iy-bbb222-open-on { opacity: 1 } }\n\
        @container (min-width: 400px) { .iy-ccc333 .iy-ddd444 { gap: 4px } }\n\
        :where(.iy-eee555) { font-family: inherit }\n\
        .ui-not-premint { color: #222 }\n\
        .iy-aaa111:hover { color: #333 }\n";
    let found = crate::scan_minted_classes(css);
    assert_eq!(
        found,
        vec![
            "iy-aaa111".to_string(),
            "iy-bbb222-open-on".to_string(),
            "iy-ccc333".to_string(),
            "iy-ddd444".to_string(),
            "iy-eee555".to_string(),
        ],
        "every iy-* selector token once, ui-* and pseudo-suffixed repeats excluded"
    );
}

/// `attaches_preminted` is the components' read-back gate (Button icon
/// tint et al.): true exactly when the build ships build-time CSS
/// (`--cfg idealyst_premint`) AND the application premints. Without the
/// cfg it must be false even for a preminting application — native and
/// live-web builds keep the resolved read. With the cfg it must track
/// `preminted_class_list()` per evaluation, so a runtime override flips
/// it off.
#[test]
fn attaches_preminted_requires_cfg_and_class_list() {
    let sheet = Rc::new(
        StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
            .variant("gap", "md", |_vs| StyleRules::default())
            .variant_default("gap", "md"),
    );
    let sheet = StyleSheet::premint_as(
        Rc::try_unwrap(sheet).unwrap_or_else(|_| panic!("sole owner")),
        "test.attach_gate.v1",
    );

    let preminting = StyleApplication::new(sheet.clone());
    assert!(preminting.preminted_class_list().is_some());
    #[cfg(idealyst_premint)]
    assert!(
        preminting.attaches_preminted(),
        "premint build + preminting application → the attach stamps classes"
    );
    #[cfg(not(idealyst_premint))]
    assert!(
        !preminting.attaches_preminted(),
        "without build-time CSS the attach resolves through the engine, \
         so the read-back gate must stay open"
    );

    // A runtime override disqualifies the class list, so the gate is
    // false regardless of cfg — the engine resolves this application.
    let overridden = StyleApplication::new(sheet).with_overrides(StyleRules {
        width: Some(Tokenized::Literal(Length::Px(42.0))),
        ..Default::default()
    });
    assert!(!overridden.attaches_preminted());
}

/// The `if`-empty-branch anchor sheet — the ONE style the framework
/// itself emits — must premint: it was the last un-preminted style on
/// the website corpus (a raw `StyleRules` has nothing to premint by
/// definition), and it is link-time registered because an `if` can be
/// true throughout the dump crawl and false for the first time at
/// runtime.
#[test]
fn regression_empty_absolute_sheet_premints() {
    let sheet = crate::empty_absolute_sheet();
    assert_eq!(
        sheet.premint_class(),
        Some(crate::EMPTY_ABSOLUTE_CLASS),
        "the anchor sheet carries its constant class"
    );
    let app = crate::StyleApplication::new(sheet);
    assert_eq!(
        app.preminted_class_list().as_deref(),
        Some(crate::EMPTY_ABSOLUTE_CLASS),
        "a bare application premints to exactly that class"
    );
    let rules = crate::style::resolve(&app);
    assert_eq!(
        rules.position,
        Some(crate::Position::Absolute),
        "and still resolves to the layout-neutral absolute position"
    );
}

// =============================================================================
// TextTransform::apply
// =============================================================================
//
// Backends with no text-transform property of their own (UIKit, AppKit)
// transform the STRING. Whatever they render has to match what a
// browser's `text-transform` would, or the same tree reads differently
// per platform.

use crate::TextTransform;

#[test]
fn text_transform_none_borrows_the_original() {
    let out = TextTransform::None.apply("Crew Forge");
    assert_eq!(out, "Crew Forge");
    assert!(matches!(out, std::borrow::Cow::Borrowed(_)), "None must not allocate");
}

#[test]
fn text_transform_upper_and_lower_match_css() {
    assert_eq!(TextTransform::Uppercase.apply("Crew Forge"), "CREW FORGE");
    assert_eq!(TextTransform::Lowercase.apply("Crew Forge"), "crew forge");
}

/// CSS `capitalize` upcases the first letter of every word and leaves
/// the REST of each word exactly as authored. A `to_lowercase()` first
/// — the obvious implementation — would render "iOS release" as "Ios
/// Release", which is not what a browser does.
#[test]
fn text_transform_capitalize_never_lowercases() {
    assert_eq!(TextTransform::Capitalize.apply("iOS release"), "IOS Release");
    assert_eq!(TextTransform::Capitalize.apply("crew FORGE"), "Crew FORGE");
}

/// A "word" is a run between whitespace, per CSS. Splitting on
/// non-alphabetic characters instead would capitalize after every
/// apostrophe and hyphen — "O'Brien" would come back "O'Brien" by luck
/// and "o'brien" would become "O'Brien" instead of "O'brien".
#[test]
fn text_transform_capitalize_splits_on_whitespace_only() {
    assert_eq!(TextTransform::Capitalize.apply("o'brien"), "O'brien");
    assert_eq!(TextTransform::Capitalize.apply("well-known fact"), "Well-known Fact");
    assert_eq!(TextTransform::Capitalize.apply("  padded  words "), "  Padded  Words ");
}

/// Multi-char uppercase mappings must not be truncated: German ß
/// uppercases to two characters, and `char::to_uppercase` yields an
/// iterator precisely because of cases like it.
#[test]
fn text_transform_handles_multi_char_uppercase() {
    assert_eq!(TextTransform::Uppercase.apply("straße"), "STRASSE");
    assert_eq!(TextTransform::Capitalize.apply("ßeta"), "SSeta");
}

#[test]
fn text_transform_tolerates_empty_input() {
    for t in [
        TextTransform::None,
        TextTransform::Uppercase,
        TextTransform::Lowercase,
        TextTransform::Capitalize,
    ] {
        assert_eq!(t.apply(""), "");
    }
}

/// A hot patch re-runs the root against a patched `<name>_style()`, and
/// the sheet it sees must carry the patched values. `stylesheet!` keys
/// the shared cache by the address of a function-local `static` in that
/// fn; a patch module defines its own copy of the static in its own data
/// segment, so the patched fn asks under a NEW key and builds fresh,
/// while anything still calling the old fn keeps the old sheet. This pins
/// that the cache is keyed by that address and nothing coarser — a cache
/// keyed by the sheet's name, say, would hand the patched code the stale
/// rules and a value edit would never show.
#[test]
fn a_patched_sheet_fn_with_its_own_key_static_gets_its_new_rules() {
    static BASE_KEY: u8 = 0;
    static PATCHED_KEY: u8 = 0;
    let sheet = |px: f32| {
        Rc::new(StyleSheet::r#static(StyleRules {
            padding_top: Some(Tokenized::Literal(Length::Px(px))),
            ..Default::default()
        }))
    };
    let padding = |s: &Rc<StyleSheet>| s.resolve(&VariantSet::default()).padding_top;

    let before = cached_stylesheet(&BASE_KEY as *const u8 as usize, || sheet(8.0));
    let after = cached_stylesheet(&PATCHED_KEY as *const u8 as usize, || sheet(16.0));
    assert_eq!(padding(&after), Some(Tokenized::Literal(Length::Px(16.0))));
    // The original fn's key still answers with the original sheet.
    let again = cached_stylesheet(&BASE_KEY as *const u8 as usize, || sheet(99.0));
    assert!(Rc::ptr_eq(&before, &again));
}

// --- Layered overlays: breakpoints / containers / states ------------------
//
// The contract `StyleSheet::resolve` defines for every backend:
//   base < breakpoints < containers < author axes < states < compounds
// with each layer contributing only what its own block sets.

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn layered_sheet() -> StyleSheet {
    StyleSheet::new(|_| StyleRules { min_height: px(44.0), padding_top: px(4.0), ..Default::default() })
        .variant("__bp_sm", "on", |_| StyleRules { min_height: px(0.0), ..Default::default() })
        .variant("__bp_md", "on", |_| StyleRules { padding_top: px(8.0), ..Default::default() })
        .variant("__bp_lg", "on", |_| StyleRules { padding_top: px(16.0), ..Default::default() })
        .variant("size", "big", |_| StyleRules { padding_top: px(99.0), ..Default::default() })
        .variant("__state_hovered", "on", |_| StyleRules { min_height: px(50.0), ..Default::default() })
}

fn resolve_with(sheet: &StyleSheet, on: &[(&str, &str)]) -> StyleRules {
    let mut vs = VariantSet::default();
    for (a, v) in on {
        vs.0.insert((*a).into(), (*v).into());
    }
    sheet.resolve(&vs)
}

// With every active breakpoint on in ONE resolve (how the native path
// folds them now), each arm keeps its own properties. The regression this
// replaces lived in the vocabulary's old full-overlay merge — see
// `regression_md_breakpoint_erases_sm_arm` there.
#[test]
fn one_resolve_keeps_every_active_breakpoints_properties() {
    let sheet = layered_sheet();
    let r = resolve_with(&sheet, &[("__bp_sm", "on"), ("__bp_md", "on")]);
    assert_eq!(r.min_height, px(0.0), "sm's min_height survives md");
    assert_eq!(r.padding_top, px(8.0), "md's padding applies");
}

// Breakpoints stack by RANK, not by axis name: alphabetically `__bp_lg` <
// `__bp_md`, which would let md beat lg with both on.
#[test]
fn breakpoints_stack_mobile_first_not_alphabetically() {
    let sheet = layered_sheet();
    let r = resolve_with(&sheet, &[("__bp_sm", "on"), ("__bp_md", "on"), ("__bp_lg", "on")]);
    assert_eq!(r.padding_top, px(16.0), "the widest active breakpoint wins");
}

// The rest of the contract: author axes beat breakpoints, states beat both.
#[test]
fn author_axes_beat_breakpoints_and_states_beat_both() {
    let sheet = layered_sheet();
    let r = resolve_with(&sheet, &[("__bp_lg", "on"), ("size", "big")]);
    assert_eq!(r.padding_top, px(99.0), "the variant beats the breakpoint");
    let r = resolve_with(&sheet, &[("__bp_sm", "on"), ("__state_hovered", "on")]);
    assert_eq!(r.min_height, px(50.0), "the state beats the breakpoint");
}

// `layer_mask` + `restrict_to`: a layer's share of the cascade is the
// properties its own block sets, with the values the full merge gives
// them — so a variant that overrides the layer still wins.
#[test]
fn restricted_overlay_holds_only_the_layers_own_properties() {
    let sheet = layered_sheet();
    let vs = VariantSet::default();
    let mask = sheet.layer_mask(&vs, "__bp_md");
    let full = resolve_with(&sheet, &[("__bp_md", "on")]);
    let layer = full.restrict_to(&mask);
    assert_eq!(layer.padding_top, px(8.0));
    assert_eq!(layer.min_height, None, "md never set min_height, so its layer must not re-state it");

    let mut big = VariantSet::default();
    big.0.insert("size".into(), "big".into());
    let mask = sheet.layer_mask(&big, "__bp_md");
    let full = resolve_with(&sheet, &[("__bp_md", "on"), ("size", "big")]);
    assert_eq!(full.restrict_to(&mask).padding_top, px(99.0), "the variant's value, not md's");
}

// A compound naming the layer's axis is part of that layer.
#[test]
fn layer_mask_includes_matching_compounds() {
    let sheet = layered_sheet().compound(vec![("__state_hovered", "on"), ("size", "big")], |_| StyleRules {
        opacity: Some(Tokenized::Literal(0.5)),
        ..Default::default()
    });
    let mut big = VariantSet::default();
    big.0.insert("size".into(), "big".into());
    assert!(sheet.layer_mask(&big, "__state_hovered").opacity.is_some());
    assert!(sheet.layer_mask(&VariantSet::default(), "__state_hovered").opacity.is_none(), "the compound only applies with size=big");
}

// #3861: every variant arm outranks every top-level breakpoint, so an arm
// whose rules change with width (morangroup.global's shade gradient shows
// only at `lg`, and only on the `text_right` arm) could not be written.
// A breakpoint nested in the arm applies in the arm's place.
fn side_sheet() -> StyleSheet {
    StyleSheet::new(|_| StyleRules { padding_top: px(1.0), ..Default::default() })
        .variant("__bp_lg", "on", |_| StyleRules { padding_top: px(2.0), ..Default::default() })
        .variant("side", "text_left", |_| StyleRules::default())
        .variant("side", "text_right", |_| StyleRules { padding_top: px(10.0), min_height: px(5.0), ..Default::default() })
        .variant_default("side", "text_left")
        .variant_breakpoint("side", "text_right", crate::Breakpoint::Lg, |_| StyleRules {
            padding_top: px(30.0),
            ..Default::default()
        })
        .variant_breakpoint("side", "text_right", crate::Breakpoint::Md, |_| StyleRules {
            padding_top: px(20.0),
            min_height: px(6.0),
            ..Default::default()
        })
        .variant("__state_hovered", "on", |_| StyleRules { padding_top: px(77.0), ..Default::default() })
}

#[test]
fn regression_variant_arm_outranks_every_breakpoint_3861() {
    let sheet = side_sheet();
    // Below md the arm alone.
    let r = resolve_with(&sheet, &[("side", "text_right")]);
    assert_eq!(r.padding_top, px(10.0));
    // At md the arm's md block; at lg md then lg, mobile-first, even
    // though lg was declared first.
    let r = resolve_with(&sheet, &[("side", "text_right"), ("__bp_sm", "on"), ("__bp_md", "on")]);
    assert_eq!((r.padding_top, r.min_height), (px(20.0), px(6.0)));
    let r = resolve_with(&sheet, &[("side", "text_right"), ("__bp_md", "on"), ("__bp_lg", "on")]);
    assert_eq!((r.padding_top, r.min_height), (px(30.0), px(6.0)), "lg over md, md's other property kept");
    // Another arm never sees them.
    let r = resolve_with(&sheet, &[("__bp_md", "on"), ("__bp_lg", "on")]);
    assert_eq!(r.padding_top, px(2.0), "text_left (the default) keeps the top-level lg block");
}

// The existing precedence is unchanged: the arm still beats a top-level
// breakpoint, and a state still beats the arm's nested breakpoint.
#[test]
fn arm_breakpoints_stay_in_the_arms_place() {
    let sheet = StyleSheet::new(|_| StyleRules::default())
        .variant("__bp_lg", "on", |_| StyleRules { padding_top: px(2.0), ..Default::default() })
        .variant("side", "text_right", |_| StyleRules { padding_top: px(10.0), ..Default::default() });
    let r = resolve_with(&sheet, &[("side", "text_right"), ("__bp_lg", "on")]);
    assert_eq!(r.padding_top, px(10.0), "a top-level breakpoint still loses to the arm");

    let sheet = side_sheet();
    let r = resolve_with(&sheet, &[("side", "text_right"), ("__bp_lg", "on"), ("__state_hovered", "on")]);
    assert_eq!(r.padding_top, px(77.0), "a state beats the arm's nested breakpoint");
}

// The `@media` layer of a breakpoint carries the active arm's nested
// block, which is how CSS backends (web, SSR) draw it.
#[test]
fn layer_mask_carries_the_active_arms_breakpoint() {
    let sheet = side_sheet();
    let mut right = VariantSet::default();
    right.0.insert("side".into(), "text_right".into());
    let mask = sheet.layer_mask(&right, "__bp_md");
    assert!(mask.padding_top.is_some() && mask.min_height.is_some());
    let full = resolve_with(&sheet, &[("side", "text_right"), ("__bp_md", "on")]);
    assert_eq!(full.restrict_to(&mask).padding_top, px(20.0));
    assert!(sheet.layer_mask(&VariantSet::default(), "__bp_md").padding_top.is_none(), "text_left nests no md block");
}

// A nested breakpoint registers its axis even without a top-level block,
// or native backends would never turn it on and CSS backends never emit
// its `@media` layer.
#[test]
fn arm_breakpoint_registers_its_breakpoint_axis() {
    let sheet = StyleSheet::new(|_| StyleRules::default())
        .variant("side", "text_right", |_| StyleRules::default())
        .variant_breakpoint("side", "text_right", crate::Breakpoint::Xl, |_| StyleRules {
            padding_top: px(3.0),
            ..Default::default()
        });
    assert!(sheet.breakpoint_axes().iter().any(|(bp, a)| *bp == crate::Breakpoint::Xl && a == "__bp_xl"));
    let r = resolve_with(&sheet, &[("side", "text_right"), ("__bp_xl", "on")]);
    assert_eq!(r.padding_top, px(3.0));
}

// A CSS backend lowers every `*_transition` into ONE `transition`
// declaration, so a layer that sets one transition must carry the whole
// merged set, or it would drop the base's transitions while it applies.
#[test]
fn restrict_to_keeps_the_transition_set_whole() {
    let t = |ms: u32| Some(Transition::new(ms, Easing::Linear));
    let full = StyleRules { background_transition: t(100), opacity_transition: t(200), min_height: px(4.0), ..Default::default() };
    let mask = StyleRules { opacity_transition: t(1), ..Default::default() };
    let layer = full.restrict_to(&mask);
    assert_eq!(layer.opacity_transition, t(200));
    assert_eq!(layer.background_transition, t(100), "the base's transition rides along");
    assert_eq!(layer.min_height, None);
    let no_transitions = full.restrict_to(&StyleRules { min_height: px(0.0), ..Default::default() });
    assert_eq!(no_transitions.background_transition, None, "untouched transitions stay with the base");
}

#[test]
fn content_key_distinguishes_fit_content_tracks() {
    let cols = |t: TrackSize| StyleRules {
        grid_template_columns: Some(vec![t, TrackSize::Fr(1.0)]),
        ..Default::default()
    };
    let fit = cols(TrackSize::FitContent(100.0));
    assert_ne!(fit.content_key(), cols(TrackSize::Px(100.0)).content_key());
    assert_ne!(fit.content_key(), cols(TrackSize::FitContent(120.0)).content_key());
    assert_eq!(fit.content_key(), cols(TrackSize::FitContent(100.0)).content_key());
}

/// A variant axis for the kernel-handle tests below.
#[derive(Copy, Clone, Debug, PartialEq)]
enum Tone {
    Quiet,
    Loud,
}

impl VariantEnum for Tone {
    fn as_variant_str(self) -> &'static str {
        match self {
            Tone::Quiet => "quiet",
            Tone::Loud => "loud",
        }
    }
}

/// Regression: the style setters accepted only this crate's legacy
/// `Signal`, so `Sheet().tone(sig)` with the handle an app gets from
/// `signal()` (the kernel's) did not compile — although the styling docs
/// and guide show exactly that. The kernel handles are now sources: they
/// report reactive, read the committed value, and follow a flushed write.
#[test]
fn regression_kernel_signal_drives_a_variant_and_an_override() {
    let world = runtime_world::World::new();
    world.enter(|| {
        let tone = runtime_world::signal(Tone::Quiet);
        let pad = runtime_world::signal(4.0_f32);

        let variant = IntoVariantSource::<Tone>::is_reactive(&tone);
        let tone_source = IntoVariantSource::<Tone>::into_variant_source(tone);
        let pad_reactive = IntoOverrideSource::<f32>::is_reactive(&pad);
        let pad_source = IntoOverrideSource::<f32>::into_override_source(pad);
        assert!(variant && pad_reactive, "a signal is a reactive source");
        assert_eq!(tone_source(), "quiet");
        assert_eq!(pad_source(), 4.0);

        tone.set(Tone::Loud);
        pad.set(12.0);
        world.flush();
        assert_eq!(tone_source(), "loud", "the source reads the committed value");
        assert_eq!(pad_source(), 12.0);
    });
}

/// The read-only halves an app passes down — `read_only()` and a `memo` —
/// are sources too.
#[test]
fn read_only_signals_and_memos_are_style_sources() {
    let world = runtime_world::World::new();
    world.enter(|| {
        let count = runtime_world::signal(0_i32);
        let loud = runtime_world::memo(move || if count.get() >= 3 { Tone::Loud } else { Tone::Quiet });
        let from_memo = loud.into_variant_source();
        let from_read = runtime_world::signal(Tone::Loud).read_only().into_variant_source();
        assert_eq!(from_memo(), "quiet");
        assert_eq!(from_read(), "loud");

        count.set(3);
        world.flush();
        assert_eq!(from_memo(), "loud", "the memo source follows its inputs");
    });
}

/// REGRESSION: `[translateX(100%), translateX(-24px)]` lost its -24 on iOS
/// and Android, where the resolved percent overwrote the px, and its 100% on
/// wgpu and CPU, where the last entry won. CSS adds them.
#[test]
fn regression_a_transform_list_adds_its_translates() {
    use crate::{Length, StaticTranslate, Transform};
    let list = vec![
        Transform::TranslateX(Length::Percent(100.0)),
        Transform::TranslateX(Length::Px(-24.0)),
        Transform::Scale(2.0),
        Transform::TranslateX(Length::Px(4.0)),
        Transform::TranslateY(Length::Percent(-50.0)),
        Transform::TranslateY(Length::Auto),
    ];
    let t = StaticTranslate::of(Some(&list));
    assert_eq!(t.x.unwrap().resolve(400.0), 380.0);
    assert_eq!(t.y.unwrap().resolve(60.0), -30.0);
    let reversed: Vec<_> = list.into_iter().rev().collect();
    assert_eq!(StaticTranslate::of(Some(&reversed)), t, "in either order");
    assert_eq!(StaticTranslate::of(None), StaticTranslate::default());
    let only = [Transform::TranslateX(Length::Full)];
    assert_eq!(StaticTranslate::of(Some(&only)).x, None, "states nothing");
}

/// A natively inset leaf (a label's text inset) sits inside the border as
/// well as the padding: borders take layout space, so an inset of the
/// padding alone puts the text on the border.
#[test]
fn content_insets_add_border_to_padding() {
    let rules = StyleRules {
        border_top_width: Some(Tokenized::Literal(1.0)),
        border_left_width: Some(Tokenized::Literal(2.0)),
        padding_top: Some(Tokenized::Literal(Length::Px(4.0))),
        padding_right: Some(Tokenized::Literal(Length::Px(8.0))),
        padding_left: Some(Tokenized::Literal(Length::Percent(10.0))),
        ..Default::default()
    };
    let i = rules.content_insets();
    assert_eq!((i.top, i.right, i.bottom, i.left), (5.0, 8.0, 0.0, 2.0));
    let stripped = rules.without_content_insets();
    assert_eq!(stripped.content_insets(), crate::EdgeInsets::ZERO);
}

/// An author's font facets layer over a leaf's own (#2837): a size alone
/// keeps the base face, a family replaces it, unset facets fall through,
/// and nothing but the four font facets comes back.
#[test]
fn typography_over_layers_author_facets_over_the_base() {
    let base = StyleRules {
        font_family: Some(FontFamily::System("ui-monospace, monospace".into())),
        font_size: Some(Tokenized::Literal(Length::Px(13.0))),
        ..Default::default()
    };
    let size_only = StyleRules {
        font_size: Some(Tokenized::Literal(Length::Px(20.0))),
        padding_left: Some(Tokenized::Literal(Length::Px(12.0))),
        color: Some(Tokenized::Literal(Color("#123456".into()))),
        ..Default::default()
    };
    let t = size_only.typography_over(&base);
    assert_eq!(t.font_size, size_only.font_size, "the author's size wins");
    assert_eq!(t.font_family, base.font_family, "a size alone keeps the base face");
    assert!(t.padding_left.is_none() && t.color.is_none(), "only font facets come back");

    let family = StyleRules {
        font_family: Some(FontFamily::System("Menlo".into())),
        font_weight: Some(FontWeight::Bold),
        font_style: Some(FontStyle::Italic),
        ..Default::default()
    };
    let t = family.typography_over(&base);
    assert_eq!(t.font_family, family.font_family);
    assert_eq!(t.font_size, base.font_size, "an unset size falls through to the base");
    assert_eq!((t.font_weight, t.font_style), (Some(FontWeight::Bold), Some(FontStyle::Italic)));

    assert_eq!(StyleRules::default().typography_over(&base), base.typography_over(&StyleRules::default()));
}

/// `FontFamily::Monospace` is the typed spelling of the `monospace` stack:
/// its stack is `monospace`, it is its own value (not equal to the
/// string), and it crosses the wire as the string every backend resolves.
#[test]
fn monospace_family_is_the_monospace_stack() {
    assert_eq!(FontFamily::Monospace.as_stack(), "monospace");
    assert_eq!(FontFamily::System("a, b".into()).as_stack(), "a, b");
    assert_eq!(FontFamily::Monospace, FontFamily::Monospace);
    assert_ne!(FontFamily::Monospace, FontFamily::System("monospace".into()));
    assert_eq!(
        crate::font_stack::first_generic(FontFamily::Monospace.as_stack()),
        Some(crate::font_stack::StackEntry::Monospace)
    );
    #[cfg(feature = "remote-serde")]
    assert_eq!(serde_json::to_string(&FontFamily::Monospace).unwrap(), "\"monospace\"");
}

/// #3866: each viewport unit resolves against its side of the viewport;
/// `dvh`/`svh`/`lvh` are the window's one height on a native backend.
#[test]
fn regression_viewport_units_resolve_against_the_viewport_3866() {
    let (w, h) = (400.0, 1000.0);
    for (l, px) in [
        (Length::Vw(50.0), 200.0),
        (Length::Vh(50.0), 500.0),
        (Length::Vmin(10.0), 40.0),
        (Length::Vmax(10.0), 100.0),
        (Length::Dvh(100.0), 1000.0),
        (Length::Svh(100.0), 1000.0),
        (Length::Lvh(100.0), 1000.0),
    ] {
        assert!(l.is_viewport_relative());
        assert_eq!(l.resolve_viewport(w, h), Length::Px(px), "{l:?}");
        let (v, unit) = l.viewport_unit().expect("a viewport unit");
        assert_eq!(Length::from_viewport_unit(v, unit), Some(l), "{unit} round trips");
    }
    for l in [Length::Px(3.0), Length::Percent(50.0), Length::Auto, Length::Full, Length::FitContent] {
        assert!(!l.is_viewport_relative());
        assert_eq!(l.resolve_viewport(w, h), l, "{l:?} is left alone");
    }
}

/// The rules-level resolver reaches every length field, the translates
/// and the transform origin, and a token whose value is a viewport unit.
#[test]
fn resolve_viewport_units_covers_fields_transforms_and_tokens() {
    // Unregistered, so it resolves to its fallback: a viewport unit.
    let token = Tokenized::Token { name: "test-hero-height-3866", fallback: Length::Vh(80.0) };
    let rules = StyleRules {
        min_height: Some(token),
        padding_top: Some(Tokenized::Literal(Length::Vw(5.0))),
        width: Some(Tokenized::Literal(Length::Px(10.0))),
        transform: Some(vec![Transform::TranslateY(Length::Vh(10.0))]),
        transform_origin: Some((Length::Vw(50.0), Length::Percent(50.0))),
        ..Default::default()
    };
    assert!(rules.has_viewport_units());
    let out = rules.resolve_viewport_units(200.0, 1000.0);
    assert!(!out.has_viewport_units());
    assert_eq!(out.min_height, Some(Tokenized::Literal(Length::Px(800.0))));
    assert_eq!(out.padding_top, Some(Tokenized::Literal(Length::Px(10.0))));
    assert_eq!(out.width, rules.width, "a px length is untouched");
    assert_eq!(out.transform, Some(vec![Transform::TranslateY(Length::Px(100.0))]));
    assert_eq!(out.transform_origin, Some((Length::Px(100.0), Length::Percent(50.0))));
    assert!(!StyleRules::default().has_viewport_units());
}

// --- Hit slop fields -------------------------------------------------------

fn slop_rules(top: f32) -> StyleRules {
    StyleRules {
        hit_slop_top: Some(Length::Px(top).into()),
        min_hit_size: Some(Length::Px(44.0).into()),
        ..Default::default()
    }
}

#[test]
fn hit_slop_fields_default_to_unset() {
    let r = StyleRules::default();
    assert!(r.hit_slop_top.is_none() && r.hit_slop_right.is_none());
    assert!(r.hit_slop_bottom.is_none() && r.hit_slop_left.is_none() && r.min_hit_size.is_none());
}

#[test]
fn merge_overlays_hit_slop_fields_per_field() {
    let base = slop_rules(4.0);
    let over = StyleRules { hit_slop_top: Some(Length::Px(9.0).into()), ..Default::default() };
    let merged = base.merge(&over);
    assert_eq!(merged.hit_slop_top, Some(Length::Px(9.0).into()));
    assert_eq!(merged.min_hit_size, Some(Length::Px(44.0).into()), "an unset field keeps the base");
}

#[test]
fn content_key_distinguishes_every_hit_slop_field() {
    let none = StyleRules::default().content_key();
    let mut seen = vec![none.clone()];
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let variants = [
        StyleRules { hit_slop_top: px(5.0), ..Default::default() },
        StyleRules { hit_slop_right: px(5.0), ..Default::default() },
        StyleRules { hit_slop_bottom: px(5.0), ..Default::default() },
        StyleRules { hit_slop_left: px(5.0), ..Default::default() },
        StyleRules { min_hit_size: px(5.0), ..Default::default() },
        StyleRules { min_hit_size: px(6.0), ..Default::default() },
    ];
    for v in variants {
        let k = v.content_key();
        assert!(!seen.contains(&k), "{k}");
        seen.push(k);
    }
}

#[test]
fn viewport_units_in_hit_slop_resolve_to_px() {
    let r = StyleRules { hit_slop_left: Some(Length::Vw(10.0).into()), ..Default::default() };
    assert!(r.has_viewport_units());
    let fixed = r.resolve_viewport_units(400.0, 800.0);
    assert_eq!(fixed.hit_slop_left, Some(Length::Px(40.0).into()));
}

/// The cache of resolved rules is keyed by the sheet's address. A sheet built
/// at the address of a dropped one got the dropped one's rules (on web, a
/// radio's row drew as a radio's dot).
#[test]
fn regression_a_sheet_at_a_dropped_sheets_address_resolves_its_own_rules() {
    for step in 0..64 {
        let width = Length::Px(step as f32);
        let sheet = Rc::new(StyleSheet::new(move |_| StyleRules { width: Some(width.into()), ..Default::default() }));
        let rules = resolve(&StyleApplication::new(sheet).override_font_size(12.0));
        assert_eq!(rules.width, Some(width.into()), "sheet {step}");
    }
}
