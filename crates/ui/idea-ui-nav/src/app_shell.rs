//! `AppShell` — the responsive "pinned sidebar on desktop, drawer on mobile"
//! shell, mount-once on the outlet model.
//!
//! This is the common shape every real app re-derives by hand: a sidebar
//! that sits pinned and in view at desktop widths and becomes an off-canvas
//! drawer (hamburger + scrim) below them. Hand-rolling it means getting the
//! breakpoint read, the scroll containment, and the height chain right — and,
//! naively, building the sidebar TWICE (once for the drawer panel, once for
//! the pinned column), each run re-firing its resource fetches.
//!
//! `AppShell` builds everything exactly once. The sidebar lives in a single
//! always-mounted panel; "pinned vs drawer" is STATIC breakpoint styling —
//! `__bp_*` overlays that compile to real `@media (min-width: …)` rules on
//! web and SSR, so a server-rendered page is viewport-correct on first
//! paint with no JS, and a live resize re-pins with zero Rust work. Only
//! the drawer's `is_open` is reactive. Crossing the breakpoint never
//! remounts anything, so sidebar state and in-flight work survive resizes
//! — and the main content (where you splat `{nav.outlet}`) never moves,
//! which is exactly the stable-outlet pattern the one-shot outlet requires.
//!
//! ```ignore
//! SwapNavigator::new(&HOME)
//!     .screen(HOME, |_| Screen::new(/* … */))
//!     .layout(|nav| ui! {
//!         AppShell(sidebar = vec![/* nav links, header … */], is_open = drawer_open) {
//!             // Stable spot for the one-shot outlet:
//!             { nav.outlet }
//!         }
//!     })
//! ```
//!
//! Below the pin, the drawer slides over the screen. With
//! `drawer_motion = DrawerMotion::Push` the screen slides aside with it
//! instead, on the same ease and over the same [`SIDEBAR_SLIDE_MS`], by the
//! drawer's width: it is moved, not laid out narrower. The scrim stays over
//! the moved screen, and a tap on it still closes the drawer. Under the
//! reduce-motion setting a pushed screen and its drawer move at once; the
//! scrim still fades. Pinned layouts are the same for both.
//!
//! The panel runs the full height of the leading edge in both forms, so
//! its content takes the safe area of the three screen edges it touches
//! (top, bottom, leading): the sidebar's rows clear the status bar and the
//! home indicator while its background runs under them. Don't add a
//! sidebar spacer for the status bar.
//!
//! The panel paints that background edge to edge, in `panel_background`
//! (default [`SurfaceColor::Surface`]). A sidebar with its own colour names
//! it there: a fill on the sidebar content stops at the safe area, and the
//! panel's shows above and below it.
//!
//! The panel also draws the rule that parts it from the page, on its
//! trailing side (`panel_edge`, on by default). It runs the full height,
//! under the status bar and home indicator, which a border on the sidebar's
//! content cannot. A sidebar that draws its own trailing border passes
//! `panel_edge = false`.
//!
//! Opening the drawer takes focus off whichever text field holds it, and
//! the soft keyboard goes with it, however it opens: the hamburger, a
//! swipe the app handles, or its own `is_open.set(true)`. A field that
//! refuses the blur (`on_blur` returning `BlurOutcome::Keep`) keeps both.
//! `dismiss_keyboard = false` leaves focus alone.
//!
//! The author's hamburger (in a header inside `children`) toggles `is_open`
//! and hides itself when [`sidebar_pinned`] reports true; sidebar links close
//! the drawer only when unpinned (`if !sidebar_pinned(pin_at) { is_open.set(false) }`).
//!
//! `width` may be a signal too — a collapsible rail passes
//! `width = rx!(if collapsed.get() { 64.0 } else { 280.0 })` and the
//! panel, the content offset and the closed drawer's slide all follow it
//! live, the panel's width and the content's offset easing together over
//! [`SIDEBAR_SLIDE_MS`]. The sheets stay keyed on the FIRST value (they are preminted per
//! width, and a sheet first built after the crawl has no CSS); a live
//! width rides the inline layer on top, which is the one layer that never
//! keys a sheet. The cost, and the reason a static width does not pay it:
//! an inline rule beats the `@media` pin overlay, so the pinned-or-not
//! decision for those rules moves into Rust (`sidebar_pinned`), and the
//! SSR first paint of a reactive-width shell is laid out for the dump's
//! viewport rather than the reader's until hydration. A width dragged by
//! the pointer passes `resizing` while the drag runs, so it is followed at
//! once, and a saved width passes `sheet_width`.

use std::cell::Cell;

use idea_theme::extensible::with_idea_theme;
use idea_theme::theme::IdeaTheme;
use idea_ui::{Surface, SurfaceColor};
use runtime_core::{
    component, current_breakpoint, effect, reduce_motion, ui, untrack, Breakpoint, ChildList, Color,
    Easing, Element, FlexDirection, IdealystSchema, Length, Overflow, PointerEvents, Position,
    Reactive, SafeAreaSides, Signal, StyleApplication, StyleRules, StyleSheet, Tokenized, Transform,
    Transition,
};

/// How long the sidebar takes to slide, open, close or change width, in
/// ms: for what an app's sidebar content animates alongside it.
pub const SIDEBAR_SLIDE_MS: u32 = 240;
const SLIDE_MS: u32 = SIDEBAR_SLIDE_MS;

// Sibling stacking (`StyleRules::z_index`). The content is ALWAYS raised:
// an explicit z makes it contain its subtree, so nothing inside the page
// with its own z (a table's frozen column is sticky, which stacks at 1)
// can compete with the scrim or the drawer at the shell's level.
const CONTENT_Z: i32 = 1;
const SCRIM_Z: i32 = 2;
/// The drawer covers the scrim, which covers the content.
const DRAWER_Z: i32 = 3;
/// The pinned column sits UNDER the content: it shares no area with the
/// content box (the content is offset by the sidebar width), but whatever
/// the page draws past its own edge — a plate's shadow, a page sliding
/// back while a rail widens — lands on the rail rather than being cut off
/// by it.
const PINNED_PANEL_Z: i32 = 0;

/// The width of the panel's trailing rule: the hairline the kit's other
/// rules are drawn at. The theme has no token for a border's width.
const PANEL_EDGE_WIDTH: f32 = 1.0;

/// The screen edges the panel touches, pinned or as a drawer: it runs the
/// full height on the leading edge, so its content clears the status bar,
/// the home indicator and a landscape notch. Never the trailing edge,
/// which borders the page.
const PANEL_SAFE_AREA: SafeAreaSides =
    SafeAreaSides(SafeAreaSides::TOP.0 | SafeAreaSides::BOTTOM.0 | SafeAreaSides::LEFT.0);

/// Reactive read: is an [`AppShell`] sidebar with this pin threshold currently
/// pinned in-flow? Call inside `rx!` / an effect so it re-fires on breakpoint
/// change — e.g. to hide the hamburger, or to close the drawer after a
/// sidebar link only when it's actually a drawer:
///
/// ```ignore
/// if !sidebar_pinned(Breakpoint::Lg) { is_open.set(false); }
/// ```
pub fn sidebar_pinned(pin_at: Breakpoint) -> bool {
    current_breakpoint().get().is_at_least(pin_at)
}

/// How an [`AppShell`]'s drawer meets the screen below the pin breakpoint.
/// A pinned sidebar has no drawer, so it looks the same either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, IdealystSchema)]
pub enum DrawerMotion {
    /// The drawer slides in over the screen (the default).
    #[default]
    Overlay,
    /// The screen slides aside with the drawer, by the drawer's width.
    Push,
}

/// Props for [`AppShell`]. `children` is the main content (put `{nav.outlet}`
/// here); `sidebar` is the panel content, built exactly once.
#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct AppShellProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// The sidebar content — nav links, header, footer. Built ONCE; the same
    /// nodes serve both the pinned column and the off-canvas drawer.
    pub sidebar: Vec<Element>,
    /// Drawer open state — only meaningful below the pin breakpoint (a pinned
    /// sidebar is always visible). The author's hamburger toggles it; the
    /// scrim and (typically) sidebar links close it.
    pub is_open: Signal<bool>,
    /// The breakpoint at (and above) which the sidebar pins in-flow.
    /// Default [`Breakpoint::Lg`] (≥ 1024 dp with the default table).
    pub pin_at: Breakpoint,
    /// What the screen does as the drawer opens: stay put under it
    /// ([`DrawerMotion::Overlay`], the default) or slide aside with it
    /// ([`DrawerMotion::Push`]). A signal or `rx!` changes it in place.
    /// Nothing moves while the sidebar is pinned.
    pub drawer_motion: DrawerMotion,
    /// Sidebar width in logical pixels. Default `280`. A signal here makes
    /// the width live (a collapsible rail) — see the module docs for what
    /// that trades away on SSR first paint.
    pub width: f32,
    /// A live `width` is being dragged: the panel and the content follow
    /// it at once. Otherwise a change eases over [`SIDEBAR_SLIDE_MS`], which
    /// under a pointer would trail it. Nothing reads it for a static width.
    pub resizing: bool,
    /// The colour of the whole panel, safe areas included. Default
    /// [`SurfaceColor::Surface`]. Give the sidebar's colour here rather
    /// than on the sidebar's content, which is inset from the status bar
    /// and the home indicator. A signal or `rx!` repaints in place.
    pub panel_background: SurfaceColor,
    /// A rule in the theme's border colour on the panel's trailing side,
    /// pinned or as a drawer, running the panel's whole height, safe areas
    /// included. Default `true`. Turn it off for a sidebar that draws its
    /// own trailing border, or for a look with no rule. A signal or `rx!`
    /// adds and removes it in place.
    pub panel_edge: bool,
    /// Opening the drawer takes focus off the text field that has it, which
    /// puts the soft keyboard away. Default `true`. Pinned, there is no
    /// drawer to open and nothing is dismissed. Turn it off for a sidebar
    /// that works on the focused field, such as an insert palette.
    pub dismiss_keyboard: bool,
    /// With a live `width`, the width the shell's sheets are built for.
    /// Default: `width`'s value at build. Pass a constant when that value is
    /// the reader's (a saved width): under `--premint-only` a sheet for a
    /// width the build's crawl never saw has no CSS. Nothing reads it for a
    /// static width.
    #[prop(static)]
    pub sheet_width: Option<f32>,
    /// The main content — the navigator outlet and everything around it.
    /// Moved out of props by `#[component(children)]`.
    pub children: Vec<Element>,
}

impl Default for AppShellProps {
    fn default() -> Self {
        Self {
            test_id: None,
            sidebar: Vec::new(),
            is_open: runtime_core::signal(false),
            pin_at: Reactive::Static(Breakpoint::Lg),
            drawer_motion: Reactive::Static(DrawerMotion::Overlay),
            width: Reactive::Static(280.0),
            resizing: Reactive::Static(false),
            panel_background: Reactive::Static(SurfaceColor::Surface),
            panel_edge: Reactive::Static(true),
            dismiss_keyboard: Reactive::Static(true),
            sheet_width: None,
            children: Vec::new(),
        }
    }
}

/// Renders the shell: main content, a tap-to-close scrim, and ONE sidebar
/// panel — pinned in view at/above `pin_at`, an off-canvas drawer below it.
/// All three are always mounted; pinning is static breakpoint styling
/// (`@media` on web/SSR); the drawer's `is_open` is reactive, and so is
/// `width` when the author passes a signal (see the module docs).
#[component(children)]
pub fn AppShell(props: AppShellProps) -> Element {
    let test_id = props.test_id;
    let is_open = props.is_open;
    let pin_at = props.pin_at.get();
    // The sheets bake THIS value; a live width overrides it inline below.
    let width_live = !props.width.is_static();
    let width_prop = props.width;
    let width = match props.sheet_width {
        Some(sheets) if width_live => sheets,
        _ => width_prop.get(),
    };
    let resizing = props.resizing;
    let drawer_motion = props.drawer_motion;
    let panel_background = props.panel_background;
    let panel_edge = props.panel_edge;
    let dismiss_keyboard = props.dismiss_keyboard;
    // A token reference, so the rule follows a theme swap.
    let edge_color = with_idea_theme(|theme| theme.colors().border.clone());
    // Under a drag every geometry transition is zeroed, inline, so the
    // edge stays under the pointer.
    let at_once = || Some(Transition::new(0, Easing::Linear));
    let content = props.children;
    let sidebar = props.sidebar;

    // The pin threshold as a breakpoint-overlay axis. Pinning is STATIC
    // breakpoint styling (not a reactive `current_breakpoint()` read):
    // on web + SSR the overlays compile to real `@media (min-width: …)`
    // rules, so a server-rendered page is viewport-correct on first
    // paint with no JS — and a live resize re-pins with no Rust work.
    // Only the drawer's `is_open` stays reactive. `Xs` has no overlay
    // axis (mobile-first base IS the xs layout); treat it as "always
    // pinned" by overlaying at every width via the base itself.
    let pin_axis: Option<&'static str> = pin_at.axis_name();

    // The screen moves only where there is a drawer: an `Xs` pin has none.
    // TRACKED.
    let pushes = {
        let drawer_motion = drawer_motion.clone();
        move || pin_axis.is_some() && drawer_motion.get() == DrawerMotion::Push
    };

    // Sheets are cached per (width, pin axis) — the width is baked into
    // rule values, so each distinct width mints its own sheet key. The
    // key packs the width bits with the axis discriminant.
    fn cache_key(width: f32, pin_axis: Option<&'static str>, which: u8) -> usize {
        let mut k = width.to_bits() as usize;
        k = k.wrapping_mul(31).wrapping_add(match pin_axis {
            None => 0,
            Some(a) => a.as_ptr() as usize,
        });
        k.wrapping_mul(31).wrapping_add(which as usize)
    }

    /// Build-time identity for the same sheet `cache_key` addresses.
    /// Deliberately NOT `cache_key`: that folds in `pin_axis.as_ptr()`, a
    /// runtime address that differs between the dump binary and the
    /// shipped wasm, so the two halves would derive different classes and
    /// every shell style would silently miss its CSS.
    ///
    /// Safe to premint because the shell mounts on the INITIAL route — the
    /// dump mounts the app, so these sheets are constructed while it is
    /// collecting. A sheet that only appears on a later route would not be
    /// (see `StyleSheet::premint_as`). The same contract is why NOTHING
    /// here may key sheet identity on `is_open`: the dump mounts the shell
    /// CLOSED and never interacts, so an "open" sheet would first construct
    /// on the user's tap — after the crawl — and its class would have no
    /// CSS (the UNCRAWLED panic under `--premint-only`). Open state is a
    /// variant AXIS on one sheet, so both arms register during the crawl.
    fn premint_id(width: f32, pin_axis: Option<&'static str>, which: &str) -> String {
        format!(
            "idea-ui-nav.v1.app_shell.{which}|w={}|pin={}",
            width.to_bits(),
            pin_axis.unwrap_or("-"),
        )
    }

    // The container's rules are CONSTANT, so they belong in a sheet, not a
    // `with_computed` layer over an empty one. A computed layer produces
    // rules at runtime under a key the dump cannot enumerate, so it can
    // never premint — `--premint-report` flagged this as
    // `computed=app_shell_container`.
    let container_sheet = runtime_core::cached_stylesheet(
        cache_key(width, pin_axis, 5),
        move || {
            let mut sheet = StyleSheet::r#static(StyleRules {
                position: Some(Position::Relative),
                width: Some(Length::Percent(100.0).into()),
                height: Some(Length::Percent(100.0).into()),
                ..Default::default()
            });
            // A pushed screen reaches past the shell's trailing edge; cut
            // it there, or on web it widens whatever scrolls the shell.
            if let Some(axis) = pin_axis {
                sheet = sheet
                    .variant("push", "on", |_| StyleRules {
                        overflow: Some(Overflow::Hidden),
                        ..Default::default()
                    })
                    .compound(vec![("push", "on"), (axis, "on")], |_| StyleRules {
                        overflow: Some(Overflow::Visible),
                        ..Default::default()
                    });
            }
            sheet.premint_as(&premint_id(width, pin_axis, "container"))
        },
    );
    let container_style = {
        let pushes = pushes.clone();
        move || {
            let app = StyleApplication::new(container_sheet.clone());
            if pushes() {
                app.with("push", "on")
            } else {
                app
            }
        }
    };

    // Main content: fills the shell; the pinned-sidebar offset is a
    // margin applied by the breakpoint overlay (the panel itself stays
    // absolute in BOTH modes, so pin/unpin never reflows the panel
    // subtree — only this wrapper's margin animates). Its stacking is
    // constant (`CONTENT_Z`); the panel's z is what flips at the pin.
    let content_sheet = runtime_core::cached_stylesheet(
        cache_key(width, pin_axis, 0),
        move || {
            let mut sheet = StyleSheet::r#static(StyleRules {
                height: Some(Length::Percent(100.0).into()),
                min_height: Some(Length::Px(0.0).into()),
                min_width: Some(Length::Px(0.0).into()),
                margin_left: Some(Length::Px(if pin_axis.is_none() { width } else { 0.0 }).into()),
                margin_left_transition: Some(Transition::new(SLIDE_MS, Easing::EaseOut)),
                z_index: Some(CONTENT_Z),
                ..Default::default()
            });
            if let Some(axis) = pin_axis {
                let slid = |x: f32| StyleRules {
                    transform: Some(vec![Transform::TranslateX(Length::Px(x))]),
                    ..Default::default()
                };
                sheet = sheet
                    .variant(axis, "on", move |_| StyleRules {
                        margin_left: Some(Length::Px(width).into()),
                        ..Default::default()
                    })
                    // `Push`. A transform, so the screen is moved and never
                    // laid out narrower. The arm restates the margin's
                    // transition: CSS `transition` is one property, so an
                    // arm naming only the transform would drop the base's.
                    .variant("push", "on", move |_| StyleRules {
                        margin_left_transition: Some(Transition::new(SLIDE_MS, Easing::EaseOut)),
                        transform_transition: Some(Transition::new(SLIDE_MS, Easing::EaseOut)),
                        ..slid(0.0)
                    })
                    // Declared so `open` is stamped for the compounds; it
                    // moves nothing without `push`.
                    .variant("open", "on", |_| StyleRules::default())
                    .compound(vec![("push", "on"), ("open", "on")], move |_| slid(width))
                    // The pin wins over a lingering `is_open`, as on the scrim.
                    .compound(vec![("push", "on"), ("open", "on"), (axis, "on")], move |_| slid(0.0));
            }
            sheet.premint_as(&premint_id(width, pin_axis, "content"))
        },
    );
    // A live width cannot ride the sheet (see `premint_id`), and an
    // inline `margin_left` would beat the pinned overlay's, so the
    // pinned-or-not read moves into Rust for that case only: below the
    // pin the content has no offset, at/above it the offset is the live
    // width. The sheet's transition still animates the inline change.
    let content_style = {
        let width_prop = width_prop.clone();
        let resizing = resizing.clone();
        let pushes = pushes.clone();
        move || {
            let mut app = StyleApplication::new(content_sheet.clone());
            // `is_open` is read only to push, so an `Overlay` screen is
            // never restyled by the drawer.
            let push = pushes();
            let open = push && is_open.get();
            if push {
                app = app.with("push", "on");
            }
            if open {
                app = app.with("open", "on");
            }
            let mut inline = StyleRules::default();
            if width_live {
                let pinned = sidebar_pinned(pin_at);
                let w = width_prop.get();
                inline.margin_left = Some(Length::Px(if pinned { w } else { 0.0 }).into());
                inline.margin_left_transition = resizing.get().then(at_once).flatten();
                if open {
                    let x = if pinned { 0.0 } else { w };
                    inline.transform = Some(vec![Transform::TranslateX(Length::Px(x))]);
                }
                if push {
                    inline.transform_transition = inline.margin_left_transition.clone();
                }
            }
            if push && reduce_motion().get() {
                inline.margin_left_transition = at_once();
                inline.transform_transition = at_once();
            }
            if width_live || inline.transform_transition.is_some() {
                app = app.with_inline(inline);
            }
            app
        }
    };

    // Scrim: base = closed (invisible, inert); opening is the `open` AXIS,
    // never a second sheet (see `premint_id`). The pinned overlay forces it
    // inert at every width past the threshold (nothing to dismiss).
    //
    // Precedence: single-axis arms merge in BTreeMap-alphabetical axis
    // order, and `__bp_*` sorts before `open` — so a bare `open` arm would
    // BEAT the pinned overlay, and an `is_open` left true across a resize
    // past the threshold would dim and intercept a pinned layout. The
    // pin-beats-open invariant therefore rides a COMPOUND arm
    // (open=on ∧ pinned=on), which merges after all single-axis arms.
    let scrim_sheet = runtime_core::cached_stylesheet(
        cache_key(width, pin_axis, 1),
        move || {
            let mut sheet = StyleSheet::r#static(StyleRules {
                position: Some(Position::Absolute),
                top: Some(Length::Px(0.0).into()),
                left: Some(Length::Px(0.0).into()),
                right: Some(Length::Px(0.0).into()),
                bottom: Some(Length::Px(0.0).into()),
                // A scrim darkens whatever is behind it, in every theme.
                // idealyst-lint-disable-next-line theme-only -- a scrim is black by definition
                background: Some(Tokenized::Literal(Color("#000000".into()))),
                opacity: Some(Tokenized::Literal(0.0)),
                pointer_events: Some(PointerEvents::None),
                opacity_transition: Some(Transition::new(SLIDE_MS, Easing::EaseOut)),
                z_index: Some(SCRIM_Z),
                ..Default::default()
            })
            .variant("open", "on", move |_| StyleRules {
                // `Xs` pins at every width: there is never a drawer to
                // dismiss, so `open` leaves the scrim inert.
                opacity: Some(Tokenized::Literal(if pin_axis.is_none() { 0.0 } else { 0.45 })),
                pointer_events: Some(if pin_axis.is_none() {
                    PointerEvents::None
                } else {
                    PointerEvents::Auto
                }),
                ..Default::default()
            });
            if let Some(axis) = pin_axis {
                sheet = sheet
                    .variant(axis, "on", |_| StyleRules {
                        opacity: Some(Tokenized::Literal(0.0)),
                        pointer_events: Some(PointerEvents::None),
                        ..Default::default()
                    })
                    .compound(vec![("open", "on"), (axis, "on")], |_| StyleRules {
                        opacity: Some(Tokenized::Literal(0.0)),
                        pointer_events: Some(PointerEvents::None),
                        ..Default::default()
                    });
            }
            sheet.premint_as(&premint_id(width, pin_axis, "scrim"))
        },
    );
    let scrim_style = {
        let scrim_sheet = scrim_sheet.clone();
        move || {
            let mut app = StyleApplication::new(scrim_sheet.clone());
            if is_open.get() {
                app = app.with("open", "on");
            }
            app
        }
    };

    // Panel: always absolute on the leading edge; the pinned overlay
    // slides it permanently in. Keeping ONE positioning mode (rather
    // than toggling in-flow/absolute) is what makes pin/unpin a pure
    // style flip with no remount. Its z flips with the pin: a drawer
    // over the scrim and the content (`DRAWER_Z`), a pinned column under
    // the content (`PINNED_PANEL_Z`). With `Xs` (no overlay axis) the
    // base IS the pinned layout. Open state is the `open` axis here too.
    // No compound needed: the `open` arm sets only the transform, which
    // agrees with the pinned arm's (translateX(0)), so merge order
    // between them cannot matter.
    // The trailing rule is the `edge` axis, on the panel itself: the panel
    // runs edge to edge, where the content seat inside it stops at the
    // safe areas. Its border insets the `Surface` by its width, so the
    // sidebar never paints over it.
    let panel_sheet = runtime_core::cached_stylesheet(
        cache_key(width, pin_axis, 2),
        move || {
            let mut sheet = StyleSheet::r#static(StyleRules {
                position: Some(Position::Absolute),
                top: Some(Length::Px(0.0).into()),
                bottom: Some(Length::Px(0.0).into()),
                left: Some(Length::Px(0.0).into()),
                width: Some(Length::Px(width).into()),
                // Explicit flex container: the web backend emits
                // `display: flex` only when a flex-container property
                // is present, and without it the inner `Surface(grow
                // = 1)` has no flex context — it sizes to content and
                // overflows the panel's bounded height, so an author
                // sidebar `scroll_view` never clamps and can't
                // scroll.
                flex_direction: Some(FlexDirection::Column),
                transform: Some(vec![Transform::TranslateX(Length::Px(if pin_axis.is_none() {
                    0.0
                } else {
                    -width
                }))]),
                transform_transition: Some(Transition::new(SLIDE_MS, Easing::EaseOut)),
                // A live width (a collapsing rail) eases with the
                // content's margin, so the panel's edge and the page's
                // travel together and what the panel clips is cut
                // progressively rather than at once.
                width_transition: Some(Transition::new(SLIDE_MS, Easing::EaseOut)),
                z_index: Some(if pin_axis.is_none() { PINNED_PANEL_Z } else { DRAWER_Z }),
                ..Default::default()
            })
            .variant("open", "on", |_| StyleRules {
                transform: Some(vec![Transform::TranslateX(Length::Px(0.0))]),
                ..Default::default()
            })
            .variant("edge", "on", move |_| StyleRules {
                border_right_width: Some(Tokenized::Literal(PANEL_EDGE_WIDTH)),
                border_right_color: Some(edge_color.clone()),
                ..Default::default()
            });
            if let Some(axis) = pin_axis {
                sheet = sheet.variant(axis, "on", |_| StyleRules {
                    transform: Some(vec![Transform::TranslateX(Length::Px(0.0))]),
                    z_index: Some(PINNED_PANEL_Z),
                    ..Default::default()
                });
            }
            sheet.premint_as(&premint_id(width, pin_axis, "panel"))
        },
    );
    let panel_style = {
        let panel_sheet = panel_sheet.clone();
        let width_prop = width_prop.clone();
        let pushes = pushes.clone();
        move || {
            let mut app = StyleApplication::new(panel_sheet.clone());
            let open = is_open.get();
            if open {
                app = app.with("open", "on");
            }
            let edge = panel_edge.get();
            if edge {
                app = app.with("edge", "on");
            }
            let mut inline = StyleRules::default();
            if width_live {
                // Same three states the sheet's arms encode — closed
                // drawer parked off-canvas by its own width, open drawer
                // and pinned column both at 0 — restated inline because
                // an inline transform beats every arm, the pinned one
                // included.
                let w = width_prop.get();
                let shown = open || sidebar_pinned(pin_at);
                // A border keeps its width in a panel 0 wide, so a sidebar
                // collapsed to nothing parks its rule just past the edge.
                let offset = if w <= 0.0 {
                    if edge { -PANEL_EDGE_WIDTH } else { 0.0 }
                } else if shown {
                    0.0
                } else {
                    -w
                };
                inline.width = Some(Length::Px(w).into());
                inline.transform = Some(vec![Transform::TranslateX(Length::Px(offset))]);
                inline.width_transition = resizing.get().then(at_once).flatten();
                inline.transform_transition = resizing.get().then(at_once).flatten();
            }
            // A pushed screen travels with the panel, so reduce-motion
            // stops both.
            if pushes() && reduce_motion().get() {
                inline.width_transition = at_once();
                inline.transform_transition = at_once();
            }
            if width_live || inline.transform_transition.is_some() {
                app = app.with_inline(inline);
            }
            app
        }
    };

    // On the change to open, whoever wrote it. Only `is_open` is tracked: a
    // drawer left open as the window narrows past the pin, or a live
    // `dismiss_keyboard`, isn't an opening.
    let was_open = Cell::new(is_open.peek());
    effect!({
        let open = is_open.get();
        let was = was_open.replace(open);
        if open && !was && untrack(|| dismiss_keyboard.get() && !sidebar_pinned(pin_at)) {
            runtime_core::dismiss_keyboard();
        }
    });

    let close = move || is_open.set(false);
    let scrim = idea_ui::testing::tag(
        ui! { pressable(on_click = close, style = scrim_style) {} },
        idea_ui::testing::part(test_id, "scrim"),
    );

    // The panel's content seat: the column the sidebar's children lay out
    // in, padded clear of the system chrome on the three screen edges the
    // panel touches (status bar, home indicator, a landscape notch). The
    // padding sits INSIDE the `Surface`, so the sidebar's background still
    // runs under the chrome and only its rows move. Not on the panel
    // itself: that has no background, so its padding would leave a strip
    // of the page showing above an open drawer. Grows and holds a
    // zero min-height so a sidebar `scroll_view` still clamps (see the
    // panel's flex column above).
    let seat_sheet = runtime_core::cached_stylesheet(
        cache_key(width, pin_axis, 6),
        move || {
            StyleSheet::r#static(StyleRules {
                flex_direction: Some(FlexDirection::Column),
                flex_grow: Some(Tokenized::Literal(1.0)),
                min_height: Some(Length::Px(0.0).into()),
                ..Default::default()
            })
            .premint_as(&premint_id(width, pin_axis, "seat"))
        },
    );
    let seat_style = move || StyleApplication::new(seat_sheet.clone());

    // The ONE sidebar build (received children, flattened and splatted).
    let panel: Element = {
        let mut children: Vec<Element> = Vec::with_capacity(sidebar.len());
        for c in sidebar {
            ChildList::append_to(c, &mut children);
        }
        ui! {
            view(style = panel_style) {
                Surface(background = panel_background, grow = 1.0) {
                    view(style = seat_style, safe_area = PANEL_SAFE_AREA) {
                        children
                    }
                }
            }
        }
    };

    let content_wrapper: Element = {
        let mut children: Vec<Element> = Vec::with_capacity(content.len());
        for c in content {
            ChildList::append_to(c, &mut children);
        }
        ui! {
            view(style = content_style) {
                children
            }
        }
    };

    // Container children: content, then scrim, then panel. Stacking comes
    // from each part's `z_index`, not from this order. Same assembled-parts
    // shape as `Drawer`.
    let panel = idea_ui::testing::tag(panel, idea_ui::testing::part(test_id, "panel"));
    idea_ui::testing::tag(ui! {
        view(style = container_style) {
            content_wrapper
            scrim
            panel
        }
    }, test_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use idea_theme::testing::{commit, with_test_world};
    use idea_ui::test_support::{classify, P, TStyle};
    use std::rc::Rc;
    use runtime_core::resolve_style;

    /// Resolve a part's style at the MOBILE base (no breakpoint overlay
    /// active) or with the `pin_at` overlay forced on — simulating
    /// "at/above the pin breakpoint" without a viewport, since pinning
    /// is static `__bp_*` overlay styling now.
    fn resolve(style: &TStyle, pinned: bool) -> Rc<StyleRules> {
        let app = match style {
            TStyle::AppFn(f) => f(),
            TStyle::App(app) => app.clone(),
            _ => panic!("unexpected style source"),
        };
        let app = if pinned { app.with("__bp_lg", "on") } else { app };
        resolve_style(&app)
    }

    /// `(content, scrim, panel)` STYLES of a built shell (the styles are
    /// extracted so tests can re-resolve after `is_open` writes).
    fn parts(shell: Element) -> (TStyle, TStyle, TStyle) {
        let children = match classify(shell) {
            P::View { children, .. } => children,
            _ => panic!("AppShell root is a view"),
        };
        assert_eq!(children.len(), 3, "content, scrim, panel");
        let mut styles = children.into_iter().map(|c| match classify(c) {
            P::View { style, .. } => style.expect("styled view"),
            P::Pressable { style, .. } => style.expect("styled pressable"),
            _ => panic!("unexpected element shape"),
        });
        let content = styles.next().unwrap();
        let scrim = styles.next().unwrap();
        let panel = styles.next().unwrap();
        (content, scrim, panel)
    }

    fn shell(is_open: Signal<bool>) -> Element {
        AppShell(AppShellProps {
            test_id: None,
            sidebar: vec![ui! { text { "SIDEBAR" } }],
            is_open,
            pin_at: Reactive::Static(Breakpoint::Lg),
            width: Reactive::Static(280.0),
            children: vec![ui! { text { "CONTENT" } }],
            ..Default::default()
        })
    }

    fn translate_x(rules: &StyleRules) -> f32 {
        rules
            .transform
            .as_ref()
            .expect("panel sets a transform")
            .iter()
            .find_map(|t| match t {
                Transform::TranslateX(Length::Px(x)) => Some(*x),
                _ => None,
            })
            .expect("panel has a translateX")
    }

    // At/above the pin breakpoint (the `__bp_lg` overlay) the SAME panel
    // is permanently slid in (even with is_open=false), the scrim is
    // inert, and the content is offset by the sidebar width — pinned
    // mode is static overlay styling, not a remount, so the SSR first
    // paint carries BOTH layouts and `@media` picks one.
    #[test]
    fn pinned_overlay_shows_panel_and_inerts_scrim() {
        with_test_world(|| {
            let (content, scrim, panel) = parts(shell(runtime_core::signal(false)));

            assert_eq!(translate_x(&resolve(&panel, true)), 0.0, "pinned panel is in view");
            assert_eq!(
                resolve(&scrim, true).pointer_events,
                Some(PointerEvents::None),
                "pinned: scrim never intercepts"
            );
            assert_eq!(
                resolve(&content, true).margin_left,
                Some(Length::Px(280.0).into()),
                "pinned: content offset by the sidebar width"
            );
        });
    }

    // The panel must be an explicit flex column. The web backend emits
    // `display: flex` only when a flex-container property is present in
    // the rules; without one the panel renders `display: block`, the
    // inner `Surface(grow = 1)`'s flex sizing is inert, and the sidebar
    // chain sizes to content — overflowing the panel's bounded height so
    // an author sidebar `scroll_view` never clamps and cannot scroll
    // (website sidebar: nav list taller than the viewport was simply
    // clipped, in both pinned and drawer modes).
    #[test]
    fn regression_panel_is_flex_column_so_sidebar_scrollers_clamp() {
        with_test_world(|| {
            let (_, _, panel) = parts(shell(runtime_core::signal(false)));

            for pinned in [false, true] {
                assert_eq!(
                    resolve(&panel, pinned).flex_direction,
                    Some(FlexDirection::Column),
                    "panel declares itself a flex column (pinned = {pinned})"
                );
            }
        });
    }

    /// #4311: the trailing rule is the panel's own border, on unless the
    /// author turns it off, pinned and as a drawer, and a live
    /// `panel_edge` adds and removes it in place.
    #[test]
    fn panel_edge_is_on_by_default_and_live() {
        with_test_world(|| {
            let edge = |panel: &TStyle, pinned| {
                let rules = resolve(panel, pinned);
                let color = rules.border_right_color.as_ref().and_then(|c| c.name().map(str::to_string));
                (rules.border_right_width.clone(), color)
            };
            let drawn = (Some(Tokenized::Literal(PANEL_EDGE_WIDTH)), Some("color-border".to_string()));
            let (_, _, panel) = parts(shell(runtime_core::signal(false)));
            assert_eq!(edge(&panel, false), drawn);
            assert_eq!(edge(&panel, true), drawn);

            let on = runtime_core::signal(false);
            let (_, _, panel) = parts(AppShell(AppShellProps {
                panel_edge: Reactive::derive(move || on.get()),
                ..Default::default()
            }));
            assert_eq!(edge(&panel, false), (None, None));
            on.set(true);
            commit();
            assert_eq!(edge(&panel, false), drawn);
        });
    }

    // THE PREMINT CRAWL CONTRACT: sheet identity must not depend on
    // `is_open`. The dump mounts the shell CLOSED and never interacts, so
    // a second "open" sheet would first construct on the user's tap —
    // after the crawl — and its class would have no CSS (`--premint-only`
    // panics UNCRAWLED; opening the mobile docs drawer was the repro).
    // Open state must be an AXIS: the same base class in both states, the
    // open state adding only an arm class minted alongside the base.
    #[test]
    fn regression_open_state_is_an_axis_not_a_second_sheet() {
        with_test_world(|| {
            let is_open = runtime_core::signal(false);
            let (_, scrim, panel) = parts(shell(is_open));
            let (content, _, _) = parts(push_shell(is_open, Reactive::Static(DrawerMotion::Push)));
            let app_of = |s: &TStyle| match s {
                TStyle::AppFn(f) => f(),
                _ => panic!("scrim/panel styles are reactive closures"),
            };
            for (which, style) in [("scrim", &scrim), ("panel", &panel), ("content", &content)] {
                is_open.set(false);
                commit();
                let closed = app_of(style)
                    .preminted_class_list()
                    .unwrap_or_else(|| panic!("closed {which} premints"));
                is_open.set(true);
                commit();
                let open = app_of(style)
                    .preminted_class_list()
                    .unwrap_or_else(|| panic!("open {which} premints"));
                let base = closed.split(' ').next().unwrap();
                assert_eq!(
                    open.split(' ').next().unwrap(),
                    base,
                    "{which}: one sheet, one base class across open states"
                );
                assert!(
                    open.contains(&format!("{base}-open-on")),
                    "{which}: opening adds only an arm class, got {open}"
                );
            }
        });
    }

    // A LIVE width follows its signal — panel width, closed-drawer slide
    // and the pinned content offset — without a rebuild. The sheets are
    // baked at the first value (premint keeps them so); the live value
    // rides the inline layer, and because an inline rule beats the
    // `@media` pin overlay, the pinned-or-not decision for those rules
    // is read in Rust. Before this, `width = rx!(…)` compiled, was read
    // once, and the rail stayed at its load-time width until a reload.
    #[test]
    fn regression_a_reactive_width_is_honoured_after_build() {
        with_test_world(|| {
            let is_open = runtime_core::signal(false);
            let w = runtime_core::signal(280.0_f32);
            let shell = AppShell(AppShellProps {
                test_id: None,
                sidebar: vec![ui! { text { "SIDEBAR" } }],
                is_open,
                pin_at: Reactive::Static(Breakpoint::Lg),
                width: Reactive::derive(move || w.get()),
                children: vec![ui! { text { "CONTENT" } }],
                ..Default::default()
            });
            let (content, _, panel) = parts(shell);

            // Below the pin (the test world's viewport is 0 wide): a
            // closed drawer parks off-canvas by its own width, and the
            // content carries no offset.
            assert_eq!(translate_x(&resolve(&panel, false)), -280.0);
            assert_eq!(resolve(&panel, false).width, Some(Length::Px(280.0).into()));
            assert_eq!(resolve(&content, false).margin_left, Some(Length::Px(0.0).into()));

            // The panel's width eases with the content's offset: a rail
            // that snapped to its width while the page slid cut its own
            // content off at once.
            assert_eq!(
                resolve(&panel, false).width_transition.map(|t| t.duration_ms),
                Some(SIDEBAR_SLIDE_MS),
                "the panel's width is animated",
            );

            w.set(64.0);
            commit();
            assert_eq!(translate_x(&resolve(&panel, false)), -64.0, "the slide follows");
            assert_eq!(
                resolve(&panel, false).width,
                Some(Length::Px(64.0).into()),
                "the panel narrows without a rebuild"
            );

            // Pin it: the content offset is the live width, the panel
            // sits at 0. Pinning is read from the viewport signal here,
            // not the `__bp_lg` arm — the inline rule outranks the arm,
            // which is exactly why the read had to move into Rust.
            runtime_core::viewport_size().set(runtime_core::ViewportSize {
                width: 1280.0,
                height: 800.0,
            });
            commit();
            assert_eq!(translate_x(&resolve(&panel, true)), 0.0);
            assert_eq!(
                resolve(&content, true).margin_left,
                Some(Length::Px(64.0).into()),
                "pinned: content offset by the LIVE width"
            );
            w.set(280.0);
            commit();
            assert_eq!(resolve(&content, true).margin_left, Some(Length::Px(280.0).into()));
        });
    }

    /// REGRESSION (CrewForge replaced AppShell with its own shell over
    /// this): the panel is absolute at every width and was the LAST
    /// sibling, so with stacking left to tree order the PINNED column
    /// painted over the page — a page plate's shadow was cut off along
    /// the rail, and a page sliding back as the rail widened slid UNDER
    /// it. Pinned, the panel must stack below the content; as a drawer,
    /// above the scrim, above the content — at every open state.
    #[test]
    fn regression_pinned_panel_stacks_under_the_content() {
        with_test_world(|| {
            let is_open = runtime_core::signal(false);
            let (content, scrim, panel) = parts(shell(is_open));
            for open in [false, true] {
                is_open.set(open);
                commit();
                let z = |s: &TStyle, pinned: bool| resolve(s, pinned).stacking_z();
                assert!(
                    z(&panel, true) < z(&content, true),
                    "pinned (open = {open}): the column paints under the page"
                );
                assert!(
                    z(&content, false) < z(&scrim, false) && z(&scrim, false) < z(&panel, false),
                    "drawer (open = {open}): content < scrim < panel"
                );
            }
        });
    }

    /// REGRESSION: the content did not contain its subtree, so anything in
    /// the page with its own z — a sticky frozen table column stacks at 1
    /// — competed with the scrim and the drawer at the shell's level and
    /// beat them both. An explicit `z_index` on the content (a CSS
    /// stacking context; native views always contain their subviews)
    /// keeps every page descendant below the scrim and the drawer.
    #[test]
    fn regression_content_contains_its_subtree_at_every_width() {
        with_test_world(|| {
            let (content, _, _) = parts(shell(runtime_core::signal(false)));
            for pinned in [false, true] {
                assert!(
                    resolve(&content, pinned).z_index.is_some(),
                    "content sets an explicit z_index (pinned = {pinned})"
                );
            }
        });
    }

    /// A dragged width must not ease: the 240 ms slide would trail the
    /// pointer. `resizing` zeroes the geometry transitions, and letting go
    /// gives them back.
    #[test]
    fn a_resizing_shell_follows_its_width_at_once() {
        with_test_world(|| {
            let resizing = runtime_core::signal(false);
            let w = runtime_core::signal(280.0_f32);
            let (content, _, panel) = parts(AppShell(AppShellProps {
                sidebar: vec![ui! { text { "SIDEBAR" } }],
                width: Reactive::derive(move || w.get()),
                resizing: Reactive::derive(move || resizing.get()),
                sheet_width: Some(264.0),
                children: vec![ui! { text { "CONTENT" } }],
                ..Default::default()
            }));
            let ms = || {
                let (c, p) = (resolve(&content, false), resolve(&panel, false));
                [c.margin_left_transition, p.width_transition, p.transform_transition].map(|t| t.map(|t| t.duration_ms))
            };
            assert_eq!(ms(), [Some(SIDEBAR_SLIDE_MS); 3]);
            resizing.set(true);
            commit();
            assert_eq!(ms(), [Some(0); 3]);
            resizing.set(false);
            commit();
            assert_eq!(ms(), [Some(SIDEBAR_SLIDE_MS); 3]);
        });
    }

    /// The sheets are built for `sheet_width`, the same classes whatever
    /// width the reader saved, so the premint crawl has seen them.
    #[test]
    fn a_live_width_shell_builds_its_sheets_at_the_sheet_width() {
        with_test_world(|| {
            let classes = |saved: f32| {
                let (_, _, panel) = parts(AppShell(AppShellProps {
                    width: Reactive::derive(move || saved),
                    sheet_width: Some(264.0),
                    children: vec![ui! { text { "CONTENT" } }],
                    ..Default::default()
                }));
                match panel {
                    TStyle::AppFn(f) => f().preminted_class_list(),
                    _ => panic!("the panel's style is a closure"),
                }
            };
            assert_eq!(classes(264.0), classes(401.0));
        });
    }

    /// `pin_at = Xs` has no overlay axis: the BASE is the pinned layout at
    /// every width — panel in view and under the content, scrim inert
    /// even while `is_open` is true. The content was already offset for a
    /// pinned column while the panel stayed parked off-canvas.
    #[test]
    fn regression_xs_pin_is_pinned_at_every_width() {
        with_test_world(|| {
            let is_open = runtime_core::signal(true);
            let (content, scrim, panel) = parts(AppShell(AppShellProps {
                test_id: None,
                sidebar: vec![ui! { text { "SIDEBAR" } }],
                is_open,
                pin_at: Reactive::Static(Breakpoint::Xs),
                width: Reactive::Static(280.0),
                children: vec![ui! { text { "CONTENT" } }],
                ..Default::default()
            }));
            let panel = resolve(&panel, false);
            assert_eq!(translate_x(&panel), 0.0, "the column is in view");
            assert_eq!(resolve(&content, false).margin_left, Some(Length::Px(280.0).into()));
            assert!(panel.stacking_z() < resolve(&content, false).stacking_z());
            let scrim = resolve(&scrim, false);
            assert_eq!(scrim.pointer_events, Some(PointerEvents::None), "nothing to dismiss");
            assert_eq!(scrim.opacity, Some(Tokenized::Literal(0.0)));
        });
    }

    /// Every `view` in `el`'s subtree, outermost first, as `(depth,
    /// safe-area sides)`, and the depth of each text under it.
    fn walk(el: Element, depth: usize, views: &mut Vec<(usize, SafeAreaSides)>, texts: &mut Vec<usize>) {
        use runtime_vocabulary::prims::{PrimCell, TextPrim, ViewPrim};
        match el {
            Element::Owned { element, .. } => walk(*element, depth, views, texts),
            Element::Fragment(children) => {
                for c in children {
                    walk(c, depth, views, texts);
                }
            }
            Element::Item { data, children, .. } => {
                if let Some(cell) = data.downcast_ref::<PrimCell<ViewPrim>>() {
                    views.push((depth, cell.take().safe_area.map(|s| s.get()).unwrap_or(SafeAreaSides::NONE)));
                } else if data.downcast_ref::<PrimCell<TextPrim>>().is_some() {
                    texts.push(depth);
                }
                for c in children {
                    walk(c, depth + 1, views, texts);
                }
            }
            _ => {}
        }
    }

    /// The shell's `(content, panel)` elements, unresolved.
    fn content_and_panel(shell: Element) -> (Element, Element) {
        let mut children = match classify(shell) {
            P::View { children, .. } => children,
            _ => panic!("AppShell root is a view"),
        };
        assert_eq!(children.len(), 3, "content, scrim, panel");
        let panel = children.pop().unwrap();
        let _scrim = children.pop();
        (children.pop().unwrap(), panel)
    }

    // #992: the panel runs the full height of the leading edge, so on a
    // phone its first row sat under the status bar (and its last over the
    // home indicator) while the page beside it was inset. The sidebar's
    // content takes the safe area of the edges the panel touches; the
    // padding is inside the Surface so the background still bleeds under
    // the chrome, and the page's column takes none from the shell. The
    // insets themselves are applied by each backend's
    // `apply_safe_area_padding`; this pins the opt-in that drives it.
    #[test]
    fn regression_sidebar_content_clears_the_status_bar_and_home_indicator() {
        with_test_world(|| {
            let (content, panel) = content_and_panel(shell(runtime_core::signal(false)));

            let (mut views, mut texts) = (Vec::new(), Vec::new());
            walk(panel, 0, &mut views, &mut texts);
            let padded: Vec<_> = views.iter().filter(|(_, s)| !s.is_empty()).collect();
            assert_eq!(padded.len(), 1, "exactly one view in the panel takes the safe area: {views:?}");
            let (seat_depth, sides) = *padded[0];
            assert_eq!(sides, SafeAreaSides::TOP | SafeAreaSides::BOTTOM | SafeAreaSides::LEFT);
            assert!(!sides.contains(SafeAreaSides::RIGHT), "the trailing edge borders the page");
            assert!(seat_depth > 0, "not the panel itself: its padding would uncover the page above an open drawer");
            assert!(
                views.iter().any(|(d, _)| *d < seat_depth && *d > 0),
                "the seat sits inside the Surface, so the background runs under the chrome"
            );
            assert_eq!(texts, vec![seat_depth + 1], "the sidebar's content is in the seat");

            let (mut views, mut texts) = (Vec::new(), Vec::new());
            walk(content, 0, &mut views, &mut texts);
            assert!(views.iter().all(|(_, s)| s.is_empty()), "the page insets itself: {views:?}");
        });
    }

    fn push_shell(is_open: Signal<bool>, drawer_motion: Reactive<DrawerMotion>) -> Element {
        AppShell(AppShellProps {
            sidebar: vec![ui! { text { "SIDEBAR" } }],
            is_open,
            drawer_motion,
            children: vec![ui! { text { "CONTENT" } }],
            ..Default::default()
        })
    }

    fn content_x(content: &TStyle, pinned: bool) -> f32 {
        resolve(content, pinned).transform.as_ref().map_or(0.0, |_| translate_x(&resolve(content, pinned)))
    }

    /// #4325: the drawer could only cover the screen. `Push` slides the
    /// screen by the drawer's width with the panel's own transition, with
    /// a transform so it is never laid out narrower, and the scrim stays
    /// over the moved screen.
    #[test]
    fn regression_4325_push_drawer_slides_the_screen_aside() {
        with_test_world(|| {
            let is_open = runtime_core::signal(false);
            let (content, scrim, panel) = parts(push_shell(is_open, Reactive::Static(DrawerMotion::Push)));
            for (open, x) in [(false, 0.0), (true, 280.0), (false, 0.0)] {
                is_open.set(open);
                commit();
                let rules = resolve(&content, false);
                assert_eq!(translate_x(&rules), x, "open = {open}");
                assert_eq!(rules.margin_left, Some(Length::Px(0.0).into()), "moved, not narrowed");
                let t = |t: &Option<Transition>| t.as_ref().map(|t| (t.duration_ms, t.easing));
                assert_eq!(t(&rules.transform_transition), t(&resolve(&panel, false).transform_transition));
                assert!(rules.margin_left_transition.is_some(), "the pin's ease survives the arm");
                assert!(rules.stacking_z() < resolve(&scrim, false).stacking_z(), "scrim over content");
            }
        });
    }

    #[test]
    fn overlay_is_the_default_and_never_moves_the_screen() {
        with_test_world(|| {
            let is_open = runtime_core::signal(false);
            assert_eq!(AppShellProps::default().drawer_motion.get(), DrawerMotion::Overlay);
            let (content, scrim, _) = parts(shell(is_open));
            for open in [false, true] {
                is_open.set(open);
                commit();
                for pinned in [false, true] {
                    let rules = resolve(&content, pinned);
                    assert_eq!(rules.transform, None, "open = {open}, pinned = {pinned}");
                    assert_eq!(rules.transform_transition, None);
                }
                assert!(resolve(&content, false).stacking_z() < resolve(&scrim, false).stacking_z());
            }
        });
    }

    #[test]
    fn a_pinned_sidebar_never_pushes() {
        with_test_world(|| {
            let is_open = runtime_core::signal(true);
            let (content, _, _) = parts(push_shell(is_open, Reactive::Static(DrawerMotion::Push)));
            assert_eq!(content_x(&content, true), 0.0, "a lingering is_open moves nothing");

            let (content, _, _) = parts(AppShell(AppShellProps {
                is_open,
                pin_at: Reactive::Static(Breakpoint::Xs),
                drawer_motion: Reactive::Static(DrawerMotion::Push),
                ..Default::default()
            }));
            assert_eq!(resolve(&content, false).transform, None, "`Xs` pins at every width");
        });
    }

    #[test]
    fn a_live_drawer_motion_switches_in_place() {
        with_test_world(|| {
            let is_open = runtime_core::signal(true);
            let motion = runtime_core::signal(DrawerMotion::Overlay);
            let (content, _, _) = parts(push_shell(is_open, Reactive::derive(move || motion.get())));
            assert_eq!(content_x(&content, false), 0.0);
            motion.set(DrawerMotion::Push);
            commit();
            assert_eq!(content_x(&content, false), 280.0);
        });
    }

    #[test]
    fn a_pushed_screen_follows_a_live_width() {
        with_test_world(|| {
            let is_open = runtime_core::signal(true);
            let w = runtime_core::signal(280.0_f32);
            let (content, _, _) = parts(AppShell(AppShellProps {
                is_open,
                width: Reactive::derive(move || w.get()),
                drawer_motion: Reactive::Static(DrawerMotion::Push),
                ..Default::default()
            }));
            assert_eq!(content_x(&content, false), 280.0);
            w.set(200.0);
            commit();
            assert_eq!(content_x(&content, false), 200.0);
            is_open.set(false);
            commit();
            assert_eq!(content_x(&content, false), 0.0);
        });
    }

    // An `is_open` left true across a resize past the pin threshold must
    // NOT dim/intercept the pinned layout. Single-axis arms merge in
    // alphabetical axis order and `__bp_*` sorts before `open`, so the
    // open arm would win — the compound (open ∧ pinned) arm re-asserts
    // the inert scrim after all single-axis arms.
    #[test]
    fn regression_pinned_wins_over_lingering_open_scrim() {
        with_test_world(|| {
            let is_open = runtime_core::signal(true);
            let (_, scrim, _) = parts(shell(is_open));
            let rules = resolve(&scrim, true);
            assert_eq!(
                rules.pointer_events,
                Some(PointerEvents::None),
                "pinned scrim never intercepts, even while is_open lingers true"
            );
            assert_eq!(
                rules.opacity,
                Some(Tokenized::Literal(0.0)),
                "pinned scrim stays invisible, even while is_open lingers true"
            );
        });
    }

    // The mobile-first BASE (no overlay) behaves as a drawer: panel
    // slides with is_open, scrim dims/intercepts only while open,
    // content is full-bleed.
    #[test]
    fn mobile_base_behaves_as_drawer() {
        with_test_world(|| {
            let is_open = runtime_core::signal(false);
            let (content, scrim, panel) = parts(shell(is_open));

            assert_eq!(translate_x(&resolve(&panel, false)), -280.0, "closed drawer is off-screen");
            assert_eq!(resolve(&scrim, false).pointer_events, Some(PointerEvents::None));
            assert_eq!(
                resolve(&content, false).margin_left,
                Some(Length::Px(0.0).into()),
                "mobile base: content is full-bleed"
            );

            is_open.set(true);
            commit();
            assert_eq!(translate_x(&resolve(&panel, false)), 0.0, "open drawer slides in");
            assert_eq!(
                resolve(&scrim, false).pointer_events,
                Some(PointerEvents::Auto),
                "open drawer scrim intercepts (tap to close)"
            );
        });
    }
}
