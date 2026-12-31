//! The pluggable platform-skin contract.
//!
//! A `Painter` is a stateless palette + paint policy: how to draw
//! each native widget chrome (toggle, slider, text input,
//! activity indicator) plus the on-screen keyboard layout and
//! its key chrome. The renderer holds an `Rc<dyn Painter>` and
//! dispatches every per-frame paint call through it.
//!
//! Painters live in their own crates (`ios-sim`, `android-sim`)
//! and depend on this one for the trait + helper types
//! (`RectInstance`, `StagedText`, `KeySpec`, `LayoutMetrics`,
//! `rect_inst`). The preview variant crates instantiate a
//! concrete skin and hand it to the host shell at `run` time.
//!
//! The trait IS the dispatch — there is no platform enum to match
//! on, so parity is enforced by the trait and a new skin never has
//! to extend an enum.

use std::collections::HashMap;

use render_text::Buffer;

use crate::keyboard::{KeySpec, LaidKey, LayoutMetrics};
use crate::pipeline::Instance as RectInstance;
use crate::text::StagedText;

/// Visual modulation a `Painter` applies to a Button on press.
/// Returned by [`Painter::button_press_visual`] given the current
/// press progress `t` (0 = rest, 1 = fully pressed).
///
/// Two channels, each optional in the no-op sense:
/// - `text_alpha_factor` is a multiplier on the label's alpha
///   channel. iOS dims to ~0.5 at full press; M3 leaves it at 1.
/// - `bg_overlay` is a color composited on top of the resolved
///   background fill *before* the rect is queued. M3 paints an
///   8% on-primary state-layer; iOS leaves it `None`.
///
/// Painters return [`ButtonPressVisual::rest`] when `t == 0` (or
/// always, if the skin doesn't opinion press feedback).
#[derive(Copy, Clone, Debug)]
pub struct ButtonPressVisual {
    pub text_alpha_factor: f32,
    pub bg_overlay: Option<[f32; 4]>,
}

impl ButtonPressVisual {
    pub fn rest() -> Self {
        Self {
            text_alpha_factor: 1.0,
            bg_overlay: None,
        }
    }
}

/// A text input or text area to paint: what [`Painter::paint_text_field`]
/// receives. Positions are absolute logical px unless they say local.
pub struct TextFieldPaint<'a> {
    /// The field's frame: `(x, y, w, h)`.
    pub frame: (f32, f32, f32, f32),
    /// The field's content box (inside its border and padding).
    pub content: (f32, f32, f32, f32),
    /// A text area: its lines start at the content box's top. A single
    /// line sits centered in it, as a browser centers an `<input>`'s.
    pub multiline: bool,
    pub is_focused: bool,
    /// Draw the caret this frame: the field is focused, nothing is
    /// selected, and the blink is in its visible half.
    pub draw_caret: bool,
    /// The buffer shows the placeholder (the value is empty).
    pub is_placeholder: bool,
    /// The laid-out text: the value, its mask for a password, or the
    /// placeholder.
    pub buffer: &'a Buffer,
    /// How far the buffer sits right of the content box's left edge: an
    /// input's `text_align` offset, less how far it is scrolled to keep
    /// the caret in view. A text area's buffer aligns its own lines, so
    /// its offset is 0.
    pub text_offset_x: f32,
    /// How far the buffer sits below the content box's top: 0 for an
    /// input (its line is centered), and for a text area minus how far
    /// its lines are scrolled up, once they are taller than its box. A
    /// skin draws the buffer, caret and selection this far down and clips
    /// them to the frame.
    pub text_offset_y: f32,
    /// The caret, local to the buffer: `[x, line top, line height]`.
    pub caret: [f32; 3],
    /// The selection's rectangles, local to the buffer:
    /// `[x, top, width, height]`. Empty when nothing is selected or the
    /// field is not focused.
    pub selection: Vec<[f32; 4]>,
    /// [`Painter::text_selection_color`].
    pub selection_color: [f32; 4],
    pub text_color: [f32; 4],
    /// The placeholder's ink the app set (a theme's placeholder token,
    /// `update_text_input_placeholder_color`), for `is_placeholder`.
    /// `None`: the skin's own placeholder color. A skin draws the
    /// placeholder in it when set, as the native toolkits draw their hint
    /// in the color the app gives. The deprecated `paint_text_input` hook
    /// has no such parameter, so a skin that only overrides it keeps its
    /// own.
    pub placeholder_color: Option<[f32; 4]>,
    /// The field's fill, for a skin that draws its frame.
    pub field_bg: Option<[f32; 4]>,
}

impl TextFieldPaint<'_> {
    /// The rows of a rect from `top`, `h` tall, that lie inside the
    /// field's frame: `(top, height)`, or `None` when it is wholly above
    /// or below it. A text area's caret and selection go through this,
    /// so a line scrolled out of the box draws none of either.
    pub fn rows_in_frame(&self, top: f32, h: f32) -> Option<(f32, f32)> {
        let (_, fy, _, fh) = self.frame;
        let (t, b) = (top.max(fy), (top + h).min(fy + fh));
        (b > t).then_some((t, b - t))
    }
}

/// A platform skin: every paint method any of the native widgets
/// or the on-screen keyboard could need, plus the keyboard's
/// row content + inter-key spacing.
///
/// Painters are stateless w.r.t. per-widget animation — `t`,
/// `value`, `phase`, focus flags, etc. are passed in by the
/// renderer's walk. Use `Rc<dyn Painter>` to hand a skin to the
/// host; the renderer holds one for the lifetime of the frame.
///
/// A skin paints a widget at full opacity. The node's opacity (its own
/// times its ancestors', animated or not) is applied by the renderer:
/// once [`Self::paint_toggle`], [`Self::paint_slider`],
/// [`Self::paint_activity_indicator`], [`Self::paint_text_field`] or
/// [`Self::paint_selection_handle`] returns, it fades every rect and
/// text that call staged, as it fades the primitives it stages itself.
/// So a toggle, a field's text, its caret and its selection in a fading
/// sheet fade with it, and one at opacity 0 draws nothing.
pub trait Painter {
    // -----------------------------------------------------------
    // Identity
    // -----------------------------------------------------------

    /// The platform identity this skin presents to the framework.
    /// `WgpuBackend::platform_impl` delegates here so author code reading
    /// `runtime_shared::platform()` sees the skin's emulated host
    /// (e.g. `Custom("Sim")` for the ios-sim / android-sim skins
    /// — the renderer is wgpu under the hood, but as far as the
    /// app is concerned it's running in a simulator).
    ///
    /// Default is `Custom("")` (no identity declared) for skins
    /// that don't care to opinion the platform read-out.
    fn platform(&self) -> runtime_shared::Platform {
        runtime_shared::Platform::Custom("")
    }

    // -----------------------------------------------------------
    // Element style defaults
    // -----------------------------------------------------------

    /// Default `StyleRules` for a `Button`. The backend merges
    /// these *underneath* the author's stylesheet, so an unstyled
    /// `button(...)` looks platform-native (iOS tinted text, M3
    /// filled-pill) while any field the author explicitly sets
    /// still wins. Painters that don't want to opinion buttons can
    /// leave the default impl, which returns an empty rules struct.
    fn button_defaults(&self) -> runtime_shared::StyleRules {
        runtime_shared::StyleRules::default()
    }

    /// Visual modulation applied to a Button at press progress
    /// `t` (0 = rest, 1 = fully pressed). The renderer
    /// interpolates `t` via the animator and calls this on every
    /// paint of a pressed (or unpressing) button, then folds the
    /// returned values into the text color and background fill.
    /// Default impl is a no-op so skins that don't care about
    /// press feedback opt out for free.
    fn button_press_visual(&self, t: f32) -> ButtonPressVisual {
        let _ = t;
        ButtonPressVisual::rest()
    }

    // -----------------------------------------------------------
    // Native widgets
    //
    // Every method has a default: the engine's standard widgets
    // (`crate::widgets::standard`), which follow the author's style.
    // A skin with a platform look of its own (the iOS and Android
    // simulators) overrides them and says so with
    // `draws_widget_frames`.
    // -----------------------------------------------------------

    /// Whether this skin draws a text input's and text area's whole
    /// frame (fill, border, corners) in [`Self::paint_text_field`].
    /// `false` by default: the renderer draws the field's box from its
    /// style like any view's, and the skin draws only what is inside.
    fn draws_widget_frames(&self) -> bool {
        false
    }

    /// Default `StyleRules` for a text input and text area, merged
    /// underneath the author's like [`Self::button_defaults`]. The
    /// default is [`crate::widgets::standard::text_input_defaults`]; a
    /// skin that draws its own frames returns empty rules.
    fn text_input_defaults(&self) -> runtime_shared::StyleRules {
        crate::widgets::standard::text_input_defaults()
    }

    /// Append rect instances for a Toggle at the given frame.
    /// `t` is the thumb position in `0..=1`; `tint` overrides the
    /// ON-state track color (else use the skin's default accent).
    #[allow(clippy::too_many_arguments)]
    fn paint_toggle(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        t: f32,
        tint: Option<[f32; 4]>,
        rects: &mut Vec<RectInstance>,
    ) {
        crate::widgets::standard::paint_toggle(x, y, w, h, t, tint, rects);
    }

    /// Append rect instances for a Slider at the given frame.
    /// `tint` overrides the active-track color.
    #[allow(clippy::too_many_arguments)]
    fn paint_slider(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        value: f32,
        min: f32,
        max: f32,
        tint: Option<[f32; 4]>,
        rects: &mut Vec<RectInstance>,
    ) {
        crate::widgets::standard::paint_slider(x, y, w, h, value, min, max, tint, rects);
    }

    /// Append rect + text instances for a text input or text area: its
    /// text, and on a focused field its selection highlight (beneath the
    /// text) and caret. See [`TextFieldPaint`] for where each goes. The
    /// default is the engine's standard field
    /// ([`crate::widgets::standard::paint_text_field`]).
    ///
    /// The renderer reads where the skin staged the field's text (the
    /// [`StagedText`] it pushes) to find the character under a press, so
    /// a skin must draw the buffer at the position its caret and
    /// selection are measured from.
    fn paint_text_field<'a>(
        &self,
        paint: &TextFieldPaint<'a>,
        rects: &mut Vec<RectInstance>,
        texts: &mut Vec<StagedText<'a>>,
    ) {
        let (x, y, w, h) = paint.frame;
        // The deprecated hook places a text area's lines at the content
        // box's top, so its scroll moves that top.
        let (cx, cy, cw, ch) = paint.content;
        #[allow(deprecated)]
        self.paint_text_input(
            x,
            y,
            w,
            h,
            (cx, cy + paint.text_offset_y, cw, ch),
            paint.multiline,
            paint.is_focused,
            paint.draw_caret,
            paint.is_placeholder,
            paint.buffer,
            paint.caret[0],
            paint.text_offset_x,
            paint.text_color,
            paint.field_bg,
            rects,
            texts,
        );
    }

    /// The color a text field's selection is highlighted in. The default
    /// is the standard widgets' accent, translucent so the text reads
    /// through it.
    fn text_selection_color(&self) -> [f32; 4] {
        crate::widgets::standard::SELECTION
    }

    /// One handle of a selection made by touch (`crate::touch_select`):
    /// `caret` is the end's `[x, line top, line height]` in window
    /// coordinates, `color` the selection's accent, opaque. The default
    /// draws a stem the line's height with a round knob above the start's
    /// line or below the end's. A painter that moves the knob keeps it
    /// within the engine's reach of the stem (`HANDLE_HIT_RADIUS`, 22 px)
    /// or a finger on it misses.
    fn paint_selection_handle(
        &self,
        caret: [f32; 3],
        end: crate::touch_select::SelectionEnd,
        color: [f32; 4],
        rects: &mut Vec<RectInstance>,
    ) {
        crate::touch_select::paint_default_handle(caret, end, color, rects);
    }

    /// Append rect + text instances for a TextInput. `content` is the
    /// field's content box (inside its border and padding), absolute.
    /// `field_bg` overrides the field's fill color, for a skin that draws
    /// its frame. `text_offset_x` is how far the text and caret sit past
    /// the start of the line's room, for its `text_align`
    /// ([`crate::widgets::text_input_text_offset`]), less its scroll. A
    /// TextArea comes here too, `multiline`, at an offset of 0: its
    /// `buffer` has each line aligned already. `caret_x_local` is the
    /// caret's x in the buffer, on whichever line it is.
    ///
    /// Only [`Self::paint_text_field`]'s default calls this.
    #[deprecated(note = "override `paint_text_field`: it carries the caret's line and the selection")]
    #[allow(clippy::too_many_arguments)]
    fn paint_text_input<'a>(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        content: (f32, f32, f32, f32),
        multiline: bool,
        is_focused: bool,
        draw_caret: bool,
        is_placeholder: bool,
        buffer: &'a Buffer,
        caret_x_local: f32,
        text_offset_x: f32,
        text_color: [f32; 4],
        field_bg: Option<[f32; 4]>,
        rects: &mut Vec<RectInstance>,
        texts: &mut Vec<StagedText<'a>>,
    ) {
        let _ = (is_focused, field_bg);
        crate::widgets::standard::paint_text_input(
            (x, y, w, h),
            content,
            multiline,
            draw_caret,
            is_placeholder,
            buffer,
            caret_x_local,
            text_offset_x,
            text_color,
            rects,
            texts,
        );
    }

    /// Append rect instances for an ActivityIndicator. `phase`
    /// is the rotation phase in `[0.0, 1.0)`; `tint` overrides
    /// the skin's default spinner color.
    #[allow(clippy::too_many_arguments)]
    fn paint_activity_indicator(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        phase: f32,
        tint: Option<[f32; 4]>,
        rects: &mut Vec<RectInstance>,
    ) {
        crate::widgets::standard::paint_activity_indicator(x, y, w, h, phase, tint, rects);
    }

    // -----------------------------------------------------------
    // On-screen keyboard
    // -----------------------------------------------------------

    /// Row content for the keyboard. Called by the shared
    /// keyboard layout engine on every frame the keyboard is
    /// visible. Keep allocations light — the `Vec`s are
    /// short-lived.
    fn keyboard_rows(&self) -> Vec<Vec<KeySpec>>;

    /// Inter-key spacing knobs. Consumed by the shared layout
    /// engine; lets each skin tighten or loosen its key gaps
    /// without touching the layout math.
    fn keyboard_layout_metrics(&self) -> LayoutMetrics;

    /// Paint the keyboard overlay. The shared layout engine has
    /// already produced `keyboard_rect` (full panel) and
    /// `laid_keys` (each key's absolute screen rect). The skin
    /// is responsible for the panel background, every key's
    /// chrome, and the label glyphs.
    ///
    /// `pressed_label` is the label of a key currently
    /// highlighted as pressed (matches the `KeySpec.label` of
    /// the recently-tapped key). Painters paint that key with a
    /// darker chrome — `None` means no key is pressed.
    fn paint_keyboard<'a>(
        &self,
        keyboard_rect: (f32, f32, f32, f32),
        laid_keys: &[LaidKey],
        pressed_label: Option<&'static str>,
        glyphs: &'a HashMap<&'static str, Buffer>,
        rects: &mut Vec<RectInstance>,
        texts: &mut Vec<StagedText<'a>>,
    );

    // -----------------------------------------------------------
    // Navigator header
    // -----------------------------------------------------------

    /// Paint a navigator's header bar at the top of a screen.
    ///
    /// `rect` is the header strip's screen-space rect (always
    /// `NAV_HEADER_HEIGHT` tall, spans the navigator's width).
    /// `chrome` describes what to put in each slot — what title
    /// to draw, whether to show a back chevron, what icons go in
    /// the left and right slots, and which author-supplied
    /// colors (from per-screen options + navigator-level
    /// `header_style` / `title_style` / `button_style`) override
    /// the skin's defaults.
    ///
    /// `hit_regions` is appended to with each tappable slot's
    /// rect + action so the host's pointer dispatch can route
    /// header-bar presses back through `NavigatorControl`.
    /// Painters decide button slot positions; the renderer just
    /// trusts whatever's pushed here.
    fn paint_navigator_header<'a, 'b>(
        &self,
        rect: (f32, f32, f32, f32),
        chrome: NavigatorHeaderChrome<'a, 'b>,
        rects: &mut Vec<RectInstance>,
        texts: &mut Vec<StagedText<'a>>,
        hit_regions: &mut Vec<NavigatorHeaderHit>,
    );

    // -----------------------------------------------------------
    // Device chrome (status bar + home indicator / gesture nav)
    // -----------------------------------------------------------

    /// Reserved system-UI insets — the top status bar height,
    /// the bottom home-indicator / gesture-nav height, and any
    /// horizontal cutouts. The host writes this into the
    /// framework's reactive `safe_area_insets` signal on
    /// startup so apps using `.safe_area(...)` push their
    /// content into the safe region.
    ///
    /// Default: all zeros — backwards-compatible for any future
    /// skin that doesn't paint device chrome.
    fn safe_area_insets(&self) -> runtime_shared::EdgeInsets {
        runtime_shared::EdgeInsets::ZERO
    }

    /// Paint the simulator's mock device chrome — top status
    /// bar, bottom home indicator / gesture nav — into the
    /// renderer's top-z batch. Painters decide what to draw
    /// (clock, signal/wifi/battery icons, home pill). The
    /// status bar's clock can read `now` for a live tick.
    ///
    /// `viewport` is the full window size in logical px;
    /// `insets` is whatever this skin returned from
    /// [`Self::safe_area_insets`] so the skin can size its
    /// strips without re-computing.
    ///
    /// Default: no-op. Pre-rendered glyph buffers for the
    /// clock + status digits live on the `Host`'s
    /// `chrome_glyphs` map — the skin looks up labels by name
    /// the same way it does keyboard glyphs.
    #[allow(unused_variables)]
    fn paint_device_chrome<'a>(
        &self,
        viewport: (f32, f32),
        insets: runtime_shared::EdgeInsets,
        now: crate::time::Instant,
        glyphs: &'a HashMap<&'static str, Buffer>,
        rects: &mut Vec<RectInstance>,
        texts: &mut Vec<StagedText<'a>>,
    ) {
    }

    /// Whether the window stands for a device of fixed size. A simulator
    /// skin (bezel, status bar) answers `true`: the profile's logical size
    /// is the device's screen, and a window resize scales that canvas to
    /// fit. A skin whose window is the app's own (desktop) answers
    /// `false`: a resize changes the logical viewport, and the app lays
    /// out again at the new size, as it does on the native backends.
    fn fixed_logical_size(&self) -> bool {
        true
    }

    /// Outer corner radius of the simulated device's display,
    /// in logical px. The renderer's `device_frame` pipeline
    /// uses this to paint opaque black in the region OUTSIDE
    /// the rounded display path — replaces the older corner-
    /// mask + bezel-border combo with a single fullscreen SDF
    /// draw. Default 0 = no rounding, no device frame painted.
    fn device_corner_radius(&self) -> f32 {
        0.0
    }

    /// Labels the skin needs text buffers for in
    /// [`paint_device_chrome`]. The host pre-builds one
    /// `Buffer` per label at startup and refreshes any whose
    /// value changes (e.g., the clock once per minute). Each
    /// entry is `(key, initial_text, font_size)`; the host
    /// uses `key` to look the buffer up and `initial_text` to
    /// shape it.
    ///
    /// Default: empty — skins that don't paint device chrome
    /// don't need any glyphs.
    fn chrome_glyph_labels(&self) -> Vec<(&'static str, String, f32)> {
        Vec::new()
    }
}

/// Slots + author-supplied colors handed to
/// [`Painter::paint_navigator_header`]. Borrows everything by
/// reference: the renderer owns the underlying text buffer,
/// option strings, and color slots, and they outlive the paint
/// call.
///
/// Two lifetimes: `'a` ties the title buffer to the renderer's
/// long-lived text store; `'b` is a possibly-shorter lifetime
/// for the icon-name string slices (held inside a screen's
/// `RefCell` borrow that doesn't outlive a single frame).
pub struct NavigatorHeaderChrome<'a, 'b> {
    /// Title buffer pre-measured by the renderer. `None` when
    /// the active screen didn't set a title.
    pub title: Option<&'a Buffer>,
    /// `true` when a back chevron should appear in the left
    /// slot. The renderer decides this from stack depth (>=2)
    /// AND the absence of an explicit `header_left` override.
    pub show_back: bool,
    /// User-supplied icon name for the left slot, when set.
    /// `None` falls back to the back chevron (if `show_back`)
    /// or nothing.
    pub header_left_icon: Option<&'b str>,
    pub header_right_icon: Option<&'b str>,
    /// Height of the safe-area strip directly *above* the
    /// header rect. The skin paints the header's background
    /// upward by this amount so the bg slides with the screen
    /// during a push/pop transition (otherwise the status-bar
    /// strip stays empty and visibly "ignores" the slide). The
    /// title + icons still position inside the header rect
    /// itself, not the extended bg.
    pub safe_area_top: f32,
    /// Header bar background — author override from per-screen
    /// or navigator-level style. `None` ⇒ skin default.
    pub background: Option<[f32; 4]>,
    /// Title text color — author override. `None` ⇒ skin default.
    pub title_color: Option<[f32; 4]>,
    /// Icon tint for the back chevron + any
    /// `header_left`/`header_right` icons that don't carry their
    /// own per-button tint. `None` ⇒ skin default.
    pub tint: Option<[f32; 4]>,
}

/// One tappable region of the header bar. Pushed by skins from
/// `paint_navigator_header`; consumed by the host's pointer
/// dispatch when resolving a press inside a navigator's header
/// strip.
#[derive(Copy, Clone, Debug)]
pub struct NavigatorHeaderHit {
    pub rect: (f32, f32, f32, f32),
    pub action: NavigatorHeaderAction,
}

#[derive(Copy, Clone, Debug)]
pub enum NavigatorHeaderAction {
    /// Pop the owning navigator's stack.
    Back,
    /// Fire the screen's `header_left` button's `on_press`.
    HeaderLeft,
    /// Fire the screen's `header_right` button's `on_press`.
    HeaderRight,
}
