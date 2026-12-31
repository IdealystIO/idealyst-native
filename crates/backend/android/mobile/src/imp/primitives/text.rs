//! `TextPrim` — `io.idealyst.runtime.RustLabel`, a `View` that lays out and
//! draws its own text and renders as the `TextView` it replaced (see
//! `RustLabel.kt` for why a `TextView` is too costly to build per label).
//! A selectable text (`text(selectable = true)`) is a `TextView` with
//! `setTextIsSelectable(true)` instead (`RustViewFactory.selectableText`):
//! the platform's selection, which a self-drawing label can't offer. The
//! choice is made at creation, so the functions here take or detect which
//! of the two a node is.

use crate::imp::{with_env, AndroidBackend};
use jni::objects::{GlobalRef, JValue};

pub(crate) fn create(b: &mut AndroidBackend, content: &str, selectable: bool) -> GlobalRef {
    // Built JVM-side in one call (`RustViewFactory.text` /
    // `.selectableText`).
    let view = with_env(|env| {
        let content = env.new_string(content).expect("new_string(text content)");
        let (slot, name, sig) = if selectable {
            (
                &SELECTABLE_TEXT_FACTORY,
                "selectableText",
                "(Landroid/content/Context;Ljava/lang/String;)Landroid/widget/TextView;",
            )
        } else {
            (
                &TEXT_FACTORY,
                "text",
                "(Landroid/content/Context;Ljava/lang/String;)Lio/idealyst/runtime/RustLabel;",
            )
        };
        let local = slot
            .with(|slot| {
                let method = super::super::StaticMethod::cached(
                    env,
                    slot,
                    "io/idealyst/runtime/RustViewFactory",
                    name,
                    sig,
                )?;
                // SAFETY: the arguments match the signature above.
                unsafe {
                    method.call_object(
                        env,
                        &[JValue::Object(b.context.as_obj()).as_jni(), JValue::Object(&content).as_jni()],
                    )
                }
            })
            .expect("RustViewFactory text factory failed — bundle the kotlin runtime");
        env.new_global_ref(local).unwrap()
    });
    // Install a Taffy measure function so flex layout can ask the
    // label how tall it needs to be for a given available width.
    // Without this, the framework's `Text` collapses to 0×0 and
    // every flex sibling around it gets a 0-height row — the welcome
    // screen's "Welcome to Idealyst" headline was the user-visible
    // symptom.
    let layout = b.layout_for_view(&view);
    let view_for_measure = view.clone();
    b.layout.set_measure_fn(
        layout,
        std::rc::Rc::new(move |known_dimensions, available_space| {
            let avail_w = known_dimensions
                .width
                .unwrap_or(match available_space.width {
                    runtime_layout::AvailableSpace::Definite(w) => w,
                    runtime_layout::AvailableSpace::MaxContent => f32::INFINITY,
                    runtime_layout::AvailableSpace::MinContent => {
                        min_content_width(&view_for_measure, selectable)
                    }
                });
            measure_textview(&view_for_measure, avail_w, known_dimensions, selectable)
        }),
    );
    view
}

// =============================================================================
// Styled runs — one label whose text is a SpannableString with one
// span-set per styled run. Android's text engine wraps the mixed-style
// paragraph as a single unit, and — unlike AppKit — the label's paint
// carries its own font/color properties into unspanned ranges, so only the DELTAS
// need spans and `apply_style`'s property writes never disturb them
// (spans live in the CharSequence, not on the view). Theme swaps
// re-realize through `caps::TextOps::update_styled_text` so
// run token colors resolve against the new theme.
// =============================================================================

/// `Spanned.SPAN_EXCLUSIVE_EXCLUSIVE` — the standard "text inserted at
/// the boundaries is not styled" flag.
const SPAN_EXCLUSIVE_EXCLUSIVE: i32 = 33;

pub(crate) fn create_styled(
    b: &mut AndroidBackend,
    runs: &[runtime_shared::TextRun],
    selectable: bool,
) -> GlobalRef {
    // Reuse the full plain-text path (font-padding strip, gravity,
    // measure_fn — `View.measure` reflects the spannable once set),
    // then swap the plain string for the spanned realization.
    let view = create(b, "", selectable);
    set_styled(&view, runs);
    view
}

/// Build the `SpannableString` and hand it to `RustLabel.setText`.
pub(crate) fn set_styled(view: &GlobalRef, runs: &[runtime_shared::TextRun]) {
    with_env(|env| {
        let plain = runtime_shared::styled_text::plain_text_of(runs);
        let jplain = env.new_string(&plain).unwrap();
        let sp_class = env.find_class("android/text/SpannableString").unwrap();
        let sp = env
            .new_object(
                &sp_class,
                "(Ljava/lang/CharSequence;)V",
                &[JValue::Object(&jplain)],
            )
            .unwrap();

        // Java string indices are UTF-16 code units, NOT byte offsets —
        // a Rust byte range would corrupt spans on any non-ASCII text.
        let mut start: i32 = 0;
        for run in runs {
            let len = run.text.encode_utf16().count() as i32;
            let end = start + len;
            if let Some(style) = &run.style {
                fn set_span(
                    env: &mut jni::JNIEnv,
                    sp: &jni::objects::JObject,
                    span: jni::objects::JObject,
                    start: i32,
                    end: i32,
                ) {
                    let _ = env.call_method(
                        sp,
                        "setSpan",
                        "(Ljava/lang/Object;III)V",
                        &[
                            JValue::Object(&span),
                            JValue::Int(start),
                            JValue::Int(end),
                            JValue::Int(SPAN_EXCLUSIVE_EXCLUSIVE),
                        ],
                    );
                }
                if let Some(bg) = &style.background {
                    if let Some(packed) =
                        backend_android_core::helpers::parse_color(&bg.resolve().0)
                    {
                        let cls = env.find_class("android/text/style/BackgroundColorSpan").unwrap();
                        let span = env.new_object(&cls, "(I)V", &[JValue::Int(packed)]).unwrap();
                        set_span(env, &sp, span, start, end);
                    }
                }
                if let Some(fg) = &style.color {
                    if let Some(packed) =
                        backend_android_core::helpers::parse_color(&fg.resolve().0)
                    {
                        let cls = env.find_class("android/text/style/ForegroundColorSpan").unwrap();
                        let span = env.new_object(&cls, "(I)V", &[JValue::Int(packed)]).unwrap();
                        set_span(env, &sp, span, start, end);
                    }
                }
                // Font family: the stack walked to one Android family
                // name (the same walk the plain-text path takes), set as a
                // `TypefaceSpan(String)`. A registered custom `Typeface`
                // span needs API 28, so a `Typeface` family is skipped
                // here; the generic covers the inline-code case.
                if let Some(ff @ (runtime_shared::FontFamily::System(_)
                | runtime_shared::FontFamily::Monospace)) = &style.font_family
                {
                    let family = crate::imp::font::resolve_family_name(env, ff.as_stack());
                    if let Some(family) = family {
                        let jfam = env.new_string(family).unwrap();
                        let cls = env.find_class("android/text/style/TypefaceSpan").unwrap();
                        let span = env
                            .new_object(&cls, "(Ljava/lang/String;)V", &[JValue::Object(&jfam)])
                            .unwrap();
                        set_span(env, &sp, span, start, end);
                    }
                }
                // Weight: Spannable has no fine-grained weight span below
                // API 28; SemiBold+ maps to the bold StyleSpan, matching
                // how the plain-text path's `Typeface.defaultFromStyle`
                // quantizes weights.
                if let Some(w) = style.font_weight {
                    if matches!(
                        w,
                        runtime_shared::FontWeight::SemiBold
                            | runtime_shared::FontWeight::Bold
                            | runtime_shared::FontWeight::ExtraBold
                            | runtime_shared::FontWeight::Black
                    ) {
                        let cls = env.find_class("android/text/style/StyleSpan").unwrap();
                        // Typeface.BOLD = 1
                        let span = env.new_object(&cls, "(I)V", &[JValue::Int(1)]).unwrap();
                        set_span(env, &sp, span, start, end);
                    }
                }
                // Italic composes with the bold span above rather than
                // replacing it: `StyleSpan.updateDrawState` ORs its own
                // style into the typeface's existing one, so BOLD + ITALIC
                // on the same range resolves to the bold-italic face.
                if style.font_style == Some(runtime_shared::FontStyle::Italic) {
                    let cls = env.find_class("android/text/style/StyleSpan").unwrap();
                    // Typeface.ITALIC = 2
                    let span = env.new_object(&cls, "(I)V", &[JValue::Int(2)]).unwrap();
                    set_span(env, &sp, span, start, end);
                }
                if let Some(u) = &style.underline {
                    // `UnderlineSpan` can only draw a solid line in the
                    // text's own colour, so anything with a pattern or a
                    // colour of its own goes through the framework's
                    // drawing span (see RustUnderlineSpan.kt for why
                    // Spannable cannot express this).
                    let pattern = match u.style {
                        runtime_shared::UnderlineStyle::Solid => 0,
                        runtime_shared::UnderlineStyle::Dotted => 1,
                        runtime_shared::UnderlineStyle::Dashed => 2,
                    };
                    let packed = u
                        .color
                        .as_ref()
                        .and_then(|c| backend_android_core::helpers::parse_color(&c.resolve().0));
                    if pattern == 0 && packed.is_none() {
                        let cls = env.find_class("android/text/style/UnderlineSpan").unwrap();
                        let span = env.new_object(&cls, "()V", &[]).unwrap();
                        set_span(env, &sp, span, start, end);
                    } else if let Ok(cls) =
                        env.find_class("io/idealyst/runtime/RustUnderlineSpan")
                    {
                        // INHERIT_COLOR = 0 (fully transparent black is
                        // never a legible underline, so it is free to
                        // stand in for "follow the text").
                        let span = env.new_object(
                            &cls,
                            "(Landroid/view/View;II)V",
                            &[
                                JValue::Object(view.as_obj()),
                                JValue::Int(packed.unwrap_or(0)),
                                JValue::Int(pattern),
                            ],
                        );
                        match span {
                            Ok(span) => set_span(env, &sp, span, start, end),
                            Err(e) => {
                                // Clear the pending exception before any
                                // further JNI call.
                                if env.exception_check().unwrap_or(false) {
                                    let _ = env.exception_clear();
                                }
                                log::error!("RustUnderlineSpan construction failed: {e}");
                            }
                        }
                    }
                }
                if style.strikes() {
                    // `StrikethroughSpan` draws one line through the range
                    // in the text's own colour, as web and Core Text do.
                    let cls = env.find_class("android/text/style/StrikethroughSpan").unwrap();
                    let span = env.new_object(&cls, "()V", &[]).unwrap();
                    set_span(env, &sp, span, start, end);
                }
                if let Some(runtime_shared::Length::Px(px)) =
                    style.font_size.as_ref().map(|t| t.resolve())
                {
                    // dip=true: framework px are density-independent, the
                    // same convention `setTextSize(COMPLEX_UNIT_DIP, …)`
                    // uses in `apply_style`.
                    let cls = env.find_class("android/text/style/AbsoluteSizeSpan").unwrap();
                    let span = env
                        .new_object(
                            &cls,
                            "(IZ)V",
                            &[JValue::Int(px.round() as i32), JValue::Bool(1)],
                        )
                        .unwrap();
                    set_span(env, &sp, span, start, end);
                }
            }
            if let Some(target) = &run.link {
                // A link run is a `RustLinkSpan` over its range: the label
                // hit-tests it on a touch, and accessibility lists it as a
                // link (RustLinkSpan.kt).
                let link_span = env.new_string(target).and_then(|jt| {
                    let cls = env.find_class("io/idealyst/runtime/RustLinkSpan")?;
                    env.new_object(&cls, "(Ljava/lang/String;)V", &[JValue::Object(&jt)])
                });
                match link_span {
                    Ok(span) => {
                        let _ = env.call_method(
                            &sp,
                            "setSpan",
                            "(Ljava/lang/Object;III)V",
                            &[
                                JValue::Object(&span),
                                JValue::Int(start),
                                JValue::Int(end),
                                JValue::Int(SPAN_EXCLUSIVE_EXCLUSIVE),
                            ],
                        );
                    }
                    Err(e) => {
                        if env.exception_check().unwrap_or(false) {
                            let _ = env.exception_clear();
                        }
                        log::error!("RustLinkSpan construction failed: {e}");
                    }
                }
            }
            start = end;
        }

        let is_label = super::super::is_label(env, &view.as_obj());
        let _ = text_call!(
            env,
            view.as_obj(),
            is_label,
            "setText",
            "(Ljava/lang/CharSequence;)V",
            [JValue::Object(&sp)]
        );
    });
}

/// The label's min-content width in dp — its widest word, from the
/// Kotlin `RustTextMeasure.minContentWidth`. A single-line view answers 0:
/// the `AT_MOST 0` probe, which truncates a one-line label to its
/// ellipsis. Asked once per view per layout pass (`MIN_CONTENT_MEMO`).
fn min_content_width(view: &GlobalRef, selectable: bool) -> f32 {
    with_env(|env| {
        let view_obj = view.as_obj();
        let density = super::super::cached_density(env, &view_obj);
        let key = view_obj.as_raw() as usize;
        let cached = super::super::MIN_CONTENT_MEMO.with(|m| m.borrow().get(&key));
        let px = cached.unwrap_or_else(|| {
            let _t = crate::phase_timer::PhaseTimer::start("min_content_probe");
            let (slot, sig) = if selectable {
                (&MIN_CONTENT_WIDTH_TEXT_VIEW, "(Landroid/widget/TextView;)I")
            } else {
                (&MIN_CONTENT_WIDTH, "(Lio/idealyst/runtime/RustLabel;)I")
            };
            let px = slot
                .with(|slot| {
                    let method = super::super::StaticMethod::cached(
                        env,
                        slot,
                        "io/idealyst/runtime/RustTextMeasure",
                        "minContentWidth",
                        sig,
                    )?;
                    // SAFETY: the argument is the view `sig` names.
                    Some(unsafe { method.call_int(env, &[JValue::Object(&view_obj).as_jni()]) })
                })
                .unwrap_or(0);
            super::super::MIN_CONTENT_MEMO.with(|m| m.borrow_mut().put(key, px));
            px
        });
        px as f32 / density
    })
}

runtime_tls::thread_local! {
    /// `RustViewFactory.text`, resolved once.
    static TEXT_FACTORY: std::cell::RefCell<Option<super::super::StaticMethod>> =
        std::cell::RefCell::new(None);

    /// `RustViewFactory.selectableText`, resolved once.
    static SELECTABLE_TEXT_FACTORY: std::cell::RefCell<Option<super::super::StaticMethod>> =
        std::cell::RefCell::new(None);

    /// `RustTextMeasure.minContentWidth(RustLabel)`, resolved once.
    static MIN_CONTENT_WIDTH: std::cell::RefCell<Option<super::super::StaticMethod>> =
        std::cell::RefCell::new(None);

    /// `RustTextMeasure.minContentWidth(TextView)`, for selectable text.
    static MIN_CONTENT_WIDTH_TEXT_VIEW: std::cell::RefCell<Option<super::super::StaticMethod>> =
        std::cell::RefCell::new(None);
}

/// Ask the label how big it wants to be for a given `available_width`:
/// `View.measure` at `AT_MOST width` (or `UNSPECIFIED` when unbounded), with
/// no height bound, through [`super::super::probe_measure`], in dp.
fn measure_textview(
    view: &GlobalRef,
    avail_w_dp: f32,
    known_dimensions: runtime_layout::Size<Option<f32>>,
    selectable: bool,
) -> runtime_layout::Size<f32> {
    use crate::measure_memo_policy::{at_most_or_unspecified, UNSPECIFIED};
    with_env(|env| {
        let view_obj = view.as_obj();
        let density = super::super::cached_density(env, &view_obj);
        let width_spec = at_most_or_unspecified(avail_w_dp, density);
        // No height constraint: UNSPECIFIED → the label picks its
        // natural height for the given width. A `max_lines` limit
        // (`setMaxLines` + `setEllipsize(END)`, `imp/style.rs`) is
        // honoured here by the label's own `onMeasure`: the height is
        // capped at that many lines and a 1-line limit measures one
        // ellipsized line, so no limit-specific code (or cache key) is
        // needed — the node is re-dirtied on every style apply.
        // A label answers directly; a selectable text's TextView is probed
        // through `View.measure` and put back at its frame (`probe_measure`).
        let (measured_w_px, measured_h_px) = if selectable {
            super::super::probe_measure(env, &view_obj, width_spec, UNSPECIFIED)
        } else {
            label_measure(env, &view_obj, width_spec, UNSPECIFIED)
        };
        // `View.measure()` returns `text + padding` (Android includes
        // setPadding in the measured size). We do NOT subtract that
        // back out here, because the framework's `apply_style` already
        // strips `padding_*` from the Taffy leaf style for text
        // nodes (see `imp::mod.rs::apply_style` text-view branch).
        // Taffy's outer-node size equals what `measure_fn` returns, so
        // returning measured (text + setPadding) yields outer = text +
        // padding once — `setPadding` then insets the glyphs visually
        // within that frame. Subtracting here would give an outer
        // frame too small for the glyphs to render in.
        let w_dp = measured_w_px as f32 / density;
        let h_dp = measured_h_px as f32 / density;
        runtime_layout::Size {
            width: known_dimensions.width.unwrap_or(w_dp.ceil()),
            height: known_dimensions.height.unwrap_or(h_dp.ceil()),
        }
    })
}

/// `RustLabel.measureSize`: the size the label's `onMeasure` gives for
/// these specs, in px, asked once per spec per layout pass (`MEASURE_MEMO`,
/// shared with `probe_measure`). A direct call rather than `View.measure`
/// through `probe_measure`: the label computes the answer without touching
/// its own state, so there is no probe to undo.
fn label_measure(env: &mut jni::JNIEnv, view: &jni::objects::JObject, width_spec: i32, height_spec: i32) -> (i32, i32) {
    super::super::memoized_measure(view, width_spec, height_spec, || {
        let packed = jcall!(
            env,
            view,
            "io/idealyst/runtime/RustLabel",
            "measureSize",
            "(II)J",
            [JValue::Int(width_spec), JValue::Int(height_spec)]
        )
        .and_then(|v| v.j())
        .unwrap_or_else(|_| {
            let _ = env.exception_clear();
            0
        });
        ((packed >> 32) as i32, packed as i32)
    })
}

pub(crate) fn update_text(node: &GlobalRef, content: &str) {
    with_env(|env| {
        let Ok(content) = env.new_string(content) else {
            let _ = env.exception_clear();
            return;
        };
        let is_label = super::super::is_label(env, &node.as_obj());
        let _ = text_call!(
            env,
            node.as_obj(),
            is_label,
            "setText",
            "(Ljava/lang/CharSequence;)V",
            [JValue::Object(&content)]
        );
    });
}

/// `TextOps::set_text_link_handler`: give a text a `RustLinkListener`
/// holding `on_activate`, so a tap on a link run (or TalkBack's links menu)
/// reaches it. Both text views take one (`LinkActivator`): a label, and a
/// selectable text's `RustSelectableText`, whose tap opens a link while a
/// long press still selects.
pub(crate) fn set_link_handler(view: &GlobalRef, on_activate: std::rc::Rc<dyn Fn(&str)>) {
    with_env(|env| {
        let activator = env
            .find_class("io/idealyst/runtime/LinkActivator")
            .and_then(|cls| env.is_instance_of(view.as_obj(), &cls))
            .unwrap_or(false);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        if !activator {
            return;
        }
        // The label owns the holder (`callback_registry`); a new handler
        // frees the one the replaced listener held.
        let ptr = crate::callback_registry::register_named(
            AndroidBackend::node_key_of(view),
            "link",
            crate::imp::callbacks::LinkCallback(on_activate),
        );
        let listener = env
            .find_class("io/idealyst/runtime/RustLinkListener")
            .and_then(|cls| env.new_object(&cls, "(J)V", &[JValue::Long(ptr)]));
        match listener {
            Ok(listener) => {
                let _ = env.call_method(
                    view.as_obj(),
                    "setLinkListener",
                    "(Lio/idealyst/runtime/RustLinkListener;)V",
                    &[JValue::Object(&listener)],
                );
            }
            Err(e) => {
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                log::error!("RustLinkListener construction failed: {e}");
                crate::callback_registry::release(ptr);
            }
        }
    });
}

/// `TextOps::font_metrics`: a detached label given the font a `text` with
/// `spec` gets (its size in dp, then the same typeface resolution as the
/// style path, `apply_resolved_font_to_textview`), measured by
/// `RustTextMeasure.fontMetrics`, which reads the label's own paint and
/// `measureSize`. The label is never attached, so it costs one view
/// allocation per question; answers are asked once per live spec.
pub(crate) fn font_metrics(
    b: &AndroidBackend,
    spec: &runtime_shared::FontSpec,
) -> Option<runtime_shared::FontMetrics> {
    with_env(|env| {
        let measured = (|| -> jni::errors::Result<(Vec<f32>, String)> {
            let empty = env.new_string("")?;
            let label = env
                .call_static_method(
                    "io/idealyst/runtime/RustViewFactory",
                    "text",
                    "(Landroid/content/Context;Ljava/lang/String;)Lio/idealyst/runtime/RustLabel;",
                    &[JValue::Object(b.context.as_obj()), JValue::Object(&empty)],
                )?
                .l()?;
            label_font_size(env, &label, spec.size)?;
            crate::imp::font::apply_resolved_font_to_textview(
                env,
                &label,
                &b.font_registry,
                Some(&spec.family),
                spec.weight,
                spec.style,
            );
            let family = resolved_family(env, b, spec);
            let array = env
                .call_static_method(
                    "io/idealyst/runtime/RustTextMeasure",
                    "fontMetrics",
                    "(Lio/idealyst/runtime/RustLabel;)[F",
                    &[JValue::Object(&label)],
                )?
                .l()?;
            let array = jni::objects::JFloatArray::from(array);
            let mut out = vec![0f32; 5];
            env.get_float_array_region(&array, 0, &mut out)?;
            Ok((out, family))
        })();
        match measured {
            Ok((m, family)) => Some(runtime_shared::FontMetrics::new(m[0], m[1], m[2], m[3], m[4] != 0.0, family)),
            Err(_) => {
                let _ = env.exception_clear();
                None
            }
        }
    })
}

/// `setTextSize(COMPLEX_UNIT_DIP, size)`: a style's `font_size` is dp, and
/// `spec.size` already carries the OS and app text scaling.
fn label_font_size(env: &mut jni::JNIEnv, label: &jni::objects::JObject, size: f32) -> jni::errors::Result<()> {
    /// `TypedValue.COMPLEX_UNIT_DIP`.
    const COMPLEX_UNIT_DIP: i32 = 1;
    env.call_method(label, "setTextSize", "(IF)V", &[JValue::Int(COMPLEX_UNIT_DIP), JValue::Float(size)])?;
    Ok(())
}

/// The family `spec` resolves to on the text path: a registered
/// typeface's family name, the Android family a stack walks to, or the
/// default `sans-serif` when neither applies.
fn resolved_family(env: &mut jni::JNIEnv, b: &AndroidBackend, spec: &runtime_shared::FontSpec) -> String {
    use runtime_shared::FontFamily;
    match &spec.family {
        FontFamily::Typeface(t)
            if b.font_registry.resolve_typeface_ref(Some(&spec.family), spec.weight, spec.style).is_some() =>
        {
            t.family_name.to_string()
        }
        f @ (FontFamily::System(_) | FontFamily::Monospace) => crate::imp::font::resolve_family_name(env, f.as_stack())
            .unwrap_or("sans-serif")
            .to_string(),
        _ => "sans-serif".to_string(),
    }
}

/// The size a label's `onMeasure` gives with no constraint, in dp: one
/// unwrapped line of its text. The font metrics parity check compares
/// this with `font_metrics`.
pub(crate) fn unconstrained_size_dp(view: &GlobalRef) -> (f32, f32) {
    with_env(|env| {
        let view_obj = view.as_obj();
        let density = super::super::cached_density(env, view_obj);
        // `MeasureSpec.UNSPECIFIED` with size 0 is the int 0.
        let (w, h) = label_measure(env, view_obj, 0, 0);
        (w as f32 / density, h as f32 / density)
    })
}
