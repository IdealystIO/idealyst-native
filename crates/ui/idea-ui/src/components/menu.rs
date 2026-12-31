//! `Menu` and its building blocks — an anchored command surface.
//!
//! `Menu` is an anchored panel (like [`Popover`](crate::components::popover::Popover))
//! whose contents you compose from [`MenuItem`], [`MenuLabel`],
//! [`MenuSeparator`], and [`SubMenu`]:
//!
//! ```ignore
//! let trigger: Ref<PressableHandle> = Ref::new();
//! let open = signal(false);
//! ui! {
//!     Button(
//!         label = "Actions",
//!         activation = PressActivation::Down,
//!         on_click = move || open.set(true),
//!         bind_to = Some(trigger),
//!     )
//!     if open.get() {
//!         Menu(target = AnchorTarget::from(trigger), on_dismiss = move || open.set(false)) {
//!             MenuLabel(text = "Edit")
//!             MenuItem(label = "Rename", on_select = on_rename)
//!             MenuItem(label = "Duplicate", on_select = on_dup)
//!             MenuSeparator()
//!             SubMenu(label = "Move to…", items = folders)
//!             MenuItem(label = "Delete", on_select = on_delete)
//!         }
//!     }
//! }
//! ```
//!
//! `activation = PressActivation::Down` opens the menu as the pointer goes
//! down on the trigger, the way desktop menu buttons behave; leave it at the
//! default and the menu opens on release, like any click.
//!
//! # Press, drag, release
//!
//! With a press-down trigger the press that opened the menu can keep going:
//! drag onto a row and release to pick it, in one motion. Rows light up
//! under the dragged pointer, a `SubMenu` row opens its flyout, and flyout
//! rows are picked the same way. Releasing anywhere else picks nothing and
//! leaves the menu open. It needs no setup: every `MenuItem` and flyout
//! row does it. A mouse, trackpad or pen works on every backend; a finger
//! works where the backend's press-down pressable reports the held touch
//! (`runtime_shared::held_press` — iOS and Android today). The mechanism is
//! `components/press_drag.rs`.
//!
//! # The keyboard
//!
//! An open menu takes the keys without taking focus (so a field it was
//! opened from keeps it): ArrowDown and ArrowUp move a highlight over the
//! rows, wrapping, Home and End jump to the first and last, and Enter or
//! Space picks the highlighted row. Rows go in on-screen order and a
//! disabled row is passed over. Only the topmost open menu (a flyout over
//! its menu) acts. While a text field holds the keyboard (a search header)
//! Home, End and Space stay the field's; the arrows and Enter still drive
//! the rows. `Select`'s menu works the same way. A `SubMenu`'s own row is
//! one of the rows: ArrowRight, Enter or Space opens its flyout with the
//! flyout's first row highlighted, and ArrowLeft or Escape closes the flyout
//! and puts the highlight back on the row. The mechanism is
//! `components/menu_keys.rs`.
//!
//! A `SubMenu` flyout mounts conditionally, so its contents are passed
//! as reconstructable [`MenuEntry`] data (mirroring `Select`'s menu),
//! whereas top-level `Menu` contents are composed children. See the
//! note on `SubMenuProps::items`.
//!
//! # A searchable menu
//!
//! `header` and `footer` pin an element outside the scrolling row area, so it
//! stays put while a long list scrolls. The framework pins the slot; the
//! CALLER owns the filtering — which keeps the slot equally usable for a
//! section heading, a hint, or a bulk action:
//!
//! ```ignore
//! let query = signal(String::new());
//! // `Field` reports edits; the CALLER owns the write that re-renders the rows.
//! let on_query: Rc<dyn Fn(String)> = Rc::new(move |v| query.set(v));
//! // A `Memo`, iterated as-is below: `for` re-renders only over a signal or
//! // memo. A plain iterator (`filter(&query.get()).iter()`) is built once.
//! let rows = memo(move || {
//!     let q = query.get().to_lowercase();
//!     options.iter().filter(|o| o.label.to_lowercase().contains(&q)).cloned().collect::<Vec<_>>()
//! });
//! ui! {
//!     Menu(
//!         target = AnchorTarget::from(trigger),
//!         on_dismiss = Some(on_dismiss),
//!         header = Some(ui! { Field(value = query, on_change = on_query) }),
//!     ) {
//!         for o in rows, key = o.id.clone() {
//!             MenuItem(label = o.label.clone(), on_select = pick(o.id.clone()))
//!         }
//!         // …plus a "No matches" row when the query filters everything out.
//!     }
//! }
//! ```
//!
//! A menu with either slot set preserves focus across row presses, so the
//! search box keeps its caret when a row is clicked.
//!
//! # A searchable SUBmenu
//!
//! `SubMenu` takes the same pair, as builders (its flyout mounts on hover, so
//! its contents are constructed per open — [`SubMenuSlot`]), and its `items`
//! take a LIVE list so a keystroke re-renders the rows without rebuilding the
//! panel the field sits on:
//!
//! ```ignore
//! let query = signal(String::new());
//! ui! {
//!     Menu(target = AnchorTarget::from(trigger), on_dismiss = Some(on_dismiss)) {
//!         SubMenu(
//!             label = "Move to…",
//!             // Built per open. The handler is built INSIDE the builder: an
//!             // `Rc` can't be moved in from the enclosing reactive scope,
//!             // while `query` — a `Copy` signal — can.
//!             header = Some(SubMenuSlot::new(move |_cx| {
//!                 let on_query: Rc<dyn Fn(String)> = Rc::new(move |v| query.set(v));
//!                 ui! { Field(value = query, on_change = on_query) }
//!             })),
//!             items = rx!({
//!                 let q = query.get().to_lowercase();
//!                 folders.iter().filter(|f| f.name.to_lowercase().contains(&q))
//!                     .map(|f| MenuEntry::new(f.name.clone(), on_move(f))).collect()
//!             }),
//!         )
//!     }
//! }
//! ```
//!
//! A slotted flyout also LATCHES once the pointer has been inside it, so
//! hover-out can't close the box you're typing in; it collapses on a row
//! pick, on Escape / an outside click, or when another submenu opens. A
//! SLOTLESS submenu is unchanged — pure hover, as before.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_core::primitives::overlay::BackdropMode;
use runtime_core::primitives::portal::{AnchorTarget, AnchorableHandle, ElementAlign, ElementSide};
use runtime_core::{
    after_ms, component, signal, ui, ChildList, IdealystSchema, IntoElement, Element, PressableHandle,
    LiveValue, Reactive, Ref, ScheduledTask, Signal, ViewHandle, component_styles, AlignItems, Color, Cursor, FlexDirection,
    FontWeight, JustifyContent, Length, TextAlign, TextTransform,
};

use crate::theme::IdeaThemeRef;

/// Grace period before a hovered-out submenu collapses. Bridges the small gap
/// between a SubMenu's trigger row and its flyout panel so moving the pointer
/// from one to the other doesn't flicker the flyout shut. Standard "hover
/// intent" delay.
const SUBMENU_HOVER_GRACE_MS: i32 = 120;


component_styles! {
    /// The styled sections of [`Menu`]'s contents — rows ([`MenuItem`],
    /// [`SubMenu`] triggers and flyout rows), section labels, separators and
    /// the checkable rows' box. The panel surface itself is `SelectStyles`'
    /// `menu` slot, shared with every dropdown.
    pub Menu<IdeaThemeRef> {
        /// A row. On a phone it is floored at the tap target's height
        /// ([`crate::touch`]) whatever holds it: the anchored panel or the
        /// sheet `sheet_on_phone` opens.
        slot item {
            extend(item_touch_target)
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.sm(),
                background: Color("transparent".into()),
                color: t.color.text(),
                // Desktop-menu proportions: ~36px rows with a real inline
                // inset, and a floor so a short-labeled menu still reads as
                // a panel rather than a tag. `xs`/`sm` here made every menu
                // read compressed.
                padding_vertical: t.spacing.sm(),
                padding_horizontal: t.spacing.md(),
                min_width: 160.0,
                border_radius: t.radius.sm(),
                font_size: t.typography.body_size(),
                text_align: TextAlign::Left,
                cursor: Cursor::Pointer,
            }
            variant active {
                #[default]
                off(_t) {}
                on(t) { background: t.color.surface_alt() }
            }
            /// A row that cannot be picked now ([`MenuItemProps::disabled`],
            /// [`MenuEntry::disabled`]): the controls' disabled dim. A
            /// disabled pressable takes no hover or focus state.
            variant dimmed {
                #[default]
                off(_t) {}
                on(_t) { opacity: crate::DISABLED_CONTROL_OPACITY }
            }
            state hovered(t) {
                background: t.color.surface_alt(),
            }
            // Focus mirrors hover (row wash) — replaces the native macOS ring.
            state focused(t) {
                background: t.color.surface_alt(),
            }
            transitions { background: 120ms EaseOut }
        }

        /// A menu row's LABEL, carrying the row's type size and color itself.
        /// 
        /// Native text widgets (UILabel / TextView / NSTextField) do not
        /// inherit either from their parent — the same gap `Tabs` documents
        /// for its own labels — so a bare text node inside `MenuItemRow`
        /// rendered at the platform default, ignoring the `body_size` the row
        /// asks for. On a 13.5px body that is a label a third too large, and
        /// it showed the moment a menu sat beside anything else: the filter
        /// panel's dimension rows towered over the column switches in the
        /// pane next to them. Web inherits through the cascade and was right
        /// all along, which is why this survived.
        slot item_label {
            base(t) {
                font_size: t.typography.body_size(),
                color: t.color.text(),
                // One line, ending in "…" when the row is narrower than the
                // label (a panel capped by `max_width`). A single-line limit
                // also zeroes the label's automatic minimum width, which is
                // what lets it shrink inside the row at all. An uncapped panel
                // is sized to its longest row, so nothing truncates there.
                max_lines: 1u32,
            }
        }

        slot label {
            base(t) {
                color: t.color.text_muted(),
                font_size: t.typography.overline_size(),
                font_weight: FontWeight::SemiBold,
                letter_spacing: 0.8,
                text_transform: TextTransform::Uppercase,
                // Inline inset tracks MenuItemRow's so the heading sits on
                // the rows' text column.
                padding_vertical: t.spacing.xs(),
                padding_horizontal: t.spacing.md(),
            }
        }

        slot separator {
            base(t) {
                height: 1.0,
                width: Length::pct(100.0),
                background: t.color.border(),
                margin_top: 4.0,
                margin_bottom: 4.0,
            }
        }

        /// Trailing chevron for SubMenu rows.
        slot chevron {
            base(t) {
                color: t.color.text_muted(),
                font_size: t.typography.body_size(),
            }
        }

        /// Leading checkbox for CHECKABLE menu rows (multi-select flyouts and
        /// composed rows via `menu_checkbox`). Box + mark are separate sheets:
        /// native text nodes don't inherit color from a parent, so the mark
        /// carries its own color and flips it with the same variant key.
        slot checkbox {
            base(t) {
                width: 16.0,
                height: 16.0,
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border_radius: t.radius.sm(),
                border_width: 1.5,
            }
            variant checked {
                #[default]
                off(t) {
                    border_color: t.color.border(),
                    background: Color("transparent".into()),
                }
                on(t) {
                    border_color: t.intent.primary.solid_bg(),
                    background: t.intent.primary.solid_bg(),
                }
            }
            transitions { background: 120ms EaseOut, border_color: 120ms EaseOut }
        }

        /// The ✓ inside the box. Always rendered, transparent while off, so
        /// toggling never reflows the row.
        slot check_mark {
            base(_t) {
                font_size: 11.0,
                font_weight: FontWeight::Bold,
                line_height: 12.0,
            }
            variant checked {
                #[default]
                off(_t) { color: Color("transparent".into()) }
                on(t) { color: t.intent.primary.solid_text() }
            }
        }
    }
}

/// A row's phone tap target: the height half of the shared floor. A row
/// spans its panel already, and keeps its own `min_width`.
fn item_touch_target(s: &mut runtime_core::SlotRestyle<'_, MenuStyles>) {
    crate::touch::touch_target_height(s);
}

/// Right-pointing chevron shown on SubMenu rows.
const CHEVRON: &str = "\u{203A}";

/// Left-pointing chevron on the back row of a SubMenu's phone sheet.
const BACK_CHEVRON: &str = "\u{2039}";

fn grow() -> Element {
    runtime_core::view(Vec::new())
        .with_style(crate::components::spacer::SpacerStyles::root())
        .into_element()
}

/// The anchored panel surface shared by `Menu` and each `SubMenu` flyout,
/// with their optional pinned `header`/`footer` slots. Delegates to the
/// family-wide scrolling panel so a long item list (or a SubMenu with many
/// entries) scrolls within a height-capped panel instead of running off the
/// bottom of the viewport; passing `None` for both slots is the plain
/// scrolling panel, so a slotless menu or flyout is unchanged. `max_width`
/// caps the panel (`None` lets it grow to its longest row).
fn slotted_panel(
    test_id: crate::testing::Id,
    children: Vec<Element>,
    header: Option<Element>,
    footer: Option<Element>,
    max_width: Option<f32>,
) -> Element {
    crate::components::menu_panel::slotted_menu_panel(test_id, children, header, footer, max_width)
}

use crate::components::press_drag::{follow_pointer_over, follow_press};

// =============================================================================
// Menu
// =============================================================================

// Reactive-by-default: `#[props]` would wrap each scalar field, but every
// data prop here is STRUCTURAL/positioning — `target`/`side`/`align`/`offset`
// feed the `anchored_overlay` builder once at render, not a reactive style
// sink. They're held bare via `#[prop(static)]`; routing them reactively is a
// separate structural change (TODO below), not a style-prop sweep.
#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct MenuProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// Element to anchor against — `AnchorTarget::from(some_ref)`.
    /// Required for the anchored panel, which panics if `None`; the phone
    /// sheet has nothing to anchor and ignores it. A preview opens the menu
    /// against a stand-in anchor: a closed menu is one its host doesn't
    /// mount.
    // TODO(reactive-sweep): route `target` to the anchored_overlay anchor
    // (structural — a live target re-anchors the panel). Kept bare for now.
    #[prop(static, example = Some(runtime_core::previews::preview_anchor()))]
    pub target: Option<AnchorTarget>,
    /// Fires on click-outside / Escape; flip your open-state signal.
    pub on_dismiss: Option<Rc<dyn Fn()>>,
    /// Which side of the anchor the panel opens toward. Default `Below`.
    /// A panel too tall for that side flips to the other one; when its rows
    /// change (a `header` search filtering them) it re-places on the side it
    /// is on, keeping the edge nearest the anchor attached.
    // TODO(reactive-sweep): route `side` to anchored_overlay `.side()`
    // (structural positioning, not a style sink). Kept bare for now.
    #[prop(static)]
    pub side: ElementSide,
    /// Alignment along the anchor's edge. Default `Start`.
    // TODO(reactive-sweep): route `align` to anchored_overlay `.align()`.
    #[prop(static)]
    pub align: ElementAlign,
    /// Gap in pixels between the anchor and the panel. Default 4.
    // TODO(reactive-sweep): route `offset` to anchored_overlay `.offset()`.
    #[prop(static)]
    #[schema(constraint = "pixels, >= 0")]
    pub offset: f32,
    /// Panel contents — compose [`MenuItem`], [`MenuLabel`],
    /// [`MenuSeparator`], and [`SubMenu`] children.
    pub children: Vec<Element>,
    /// Optional element pinned ABOVE the scrolling row area — it stays put
    /// while the rows scroll under it. A search field is the motivating case:
    /// the panel holds the box, and the CALLER owns what typing in it does
    /// (filter your own rows and pass the survivors as `children`). The
    /// framework deliberately knows nothing about the query, so a header is
    /// equally a section heading, a hint, or a bulk action.
    ///
    /// A menu with either slot set preserves focus across row presses, so a
    /// focusable header keeps its caret when a row is clicked.
    pub header: Option<Element>,
    /// Optional element pinned BELOW the scrolling row area — see
    /// [`MenuProps::header`]. Typically a "Clear" / "Add ‹what you typed›"
    /// action that must stay reachable without scrolling to the end.
    pub footer: Option<Element>,
    /// Caps the panel's width, in pixels. Rows longer than the cap end in
    /// "…" on one line. `None` (the default) sizes the panel to its longest
    /// row.
    #[prop(static)]
    #[schema(constraint = "pixels, > 0")]
    pub max_width: Option<f32>,
    /// Below `Sm`, open the rows in a bottom sheet rather than beside
    /// `target`: `header` pinned at the top, `footer` at the bottom, and a
    /// [`SubMenu`] opening its entries in a second sheet over this one.
    /// Default `false`: a menu keeps its anchored panel, with its
    /// press-drag and hover flyouts, at every width unless it asks for the
    /// sheet.
    #[prop(static)]
    pub sheet_on_phone: bool,
}

impl Default for MenuProps {
    fn default() -> Self {
        Self {
            test_id: None,
            target: None,
            on_dismiss: None,
            side: ElementSide::Below,
            align: ElementAlign::Start,
            offset: 4.0,
            children: Vec::new(),
            header: None,
            footer: None,
            max_width: None,
            sheet_on_phone: false,
        }
    }
}

/// Renders an anchored command panel containing the composed menu children,
/// positioned relative to `target`. Dismisses on Escape and on **outside
/// click** (a fullscreen transparent catcher behind the panel fires
/// `on_dismiss`, the universal dropdown/menu behavior — mirrors `Popover`).
///
/// With `sheet_on_phone = true`, below `Sm` the same rows open in a
/// bottom sheet instead, chosen when the menu mounts: a thumb cannot
/// reliably reach a panel pinned to a small trigger, and the screen's edge
/// clips one near it. The sheet slides out when the host's `if` drops the
/// menu, and its scrim, Escape and back close it even without
/// `on_dismiss`, because a sheet covers the screen.
#[component(children)]
pub fn Menu(props: MenuProps) -> Element {
    let test_id = props.test_id;
    // A pick usually closes the menu; work it starts keeps its reply while
    // whatever opened the menu stays (see `mark_overlay`).
    runtime_core::mark_overlay();

    let mut content: Vec<Element> = Vec::with_capacity(props.children.len());
    for c in props.children {
        ChildList::append_to(c, &mut content);
    }

    let on_dismiss = props.on_dismiss;

    // Mounting a menu is opening it, so the width now decides.
    if super::picker_sheet::SheetChoice::new(props.sheet_on_phone).now() {
        return menu_sheet(test_id, content, props.header, props.footer, on_dismiss);
    }
    let target = props
        .target
        .expect("Menu: required `target` prop missing — set it to an AnchorTarget from a Ref");

    // The anchored panel itself carries NO backdrop — the catcher (below) owns
    // outside-click dismissal; this `on_dismiss` is the Escape-key path.
    let mut bound =
        runtime_core::anchored_overlay(target, vec![slotted_panel(test_id, content, props.header, props.footer, props.max_width)])
        .side(props.side)
        .align(props.align)
        .offset(props.offset)
        .backdrop(BackdropMode::None)
        .trap_focus(false);
    if let Some(d) = on_dismiss.clone() {
        bound = bound.on_dismiss(move || (d)());
    }
    let anchored = bound.into_element();

    // Fullscreen transparent catcher BEHIND the panel: a tap anywhere off the
    // panel fires `on_dismiss`. A tap ON the panel lands on the panel (rendered
    // after the catcher, so above it) and doesn't dismiss. Same proven pattern
    // as `Popover`; without it the menu only closed on Escape / item-select.
    let catcher = crate::components::popover::dismiss_catcher(on_dismiss);
    let catcher = crate::testing::tag(catcher, crate::testing::part(test_id, "backdrop"));

    // Out-of-flow wrapper so the two portals don't occupy a flex slot and shift
    // the trigger's siblings on open/close (see `out_of_flow_wrapper_sheet`).
    with_test_id!(runtime_core::view(vec![catcher, anchored]), test_id)
        .with_style(crate::components::popover::out_of_flow_wrapper_sheet())
        .into_element()
}

runtime_tls::thread_local! {
    /// Liveness probes of the menus open as sheets right now, one per
    /// sheet, each owned by its `Menu`'s scope.
    ///
    /// A [`SubMenu`] is built by the caller BEFORE the `Menu` holding it
    /// runs, so it cannot be told at build time which surface it sits in,
    /// nor reach the menu through `provide`/`inject`. It asks here when it
    /// is PRESSED instead, which is always after its menu mounted. A sheet
    /// covers the screen, so while one is up any submenu row that can be
    /// pressed is in it. A probe dies with its menu's scope, which is what
    /// takes it off the list; no cleanup hook has to run.
    static MENU_SHEETS: RefCell<Vec<Signal<bool>>> = const { RefCell::new(Vec::new()) };
}

/// Whether a menu is open as a sheet: a [`SubMenu`] pressed now opens its
/// entries in a sheet of their own, and hover does not open a flyout.
fn menu_sheet_open() -> bool {
    MENU_SHEETS.with(|s| {
        let mut s = s.borrow_mut();
        s.retain(|probe| probe.is_alive());
        !s.is_empty()
    })
}

/// A `Menu`'s phone form: its rows in a column in a bottom sheet, `header`
/// pinned above them and `footer` below.
fn menu_sheet(
    test_id: crate::testing::Id,
    content: Vec<Element>,
    header: Option<Element>,
    footer: Option<Element>,
    on_dismiss: Option<Rc<dyn Fn()>>,
) -> Element {
    let probe = signal(true);
    MENU_SHEETS.with(|s| s.borrow_mut().push(probe));
    // Registers no press-drag panel (`press_drag::register_panel`), so no
    // row here is ever under a dragged press: drag-to-pick is the anchored
    // panel's gesture. A drag from the trigger crosses the scrim, and a
    // release on a row would pick for a press that only opened the menu.
    // Each slot and the rows mount once: the sheet builds its sections when
    // it opens, and this sheet opens once (the host's `if` builds a new
    // `Menu` for the next open).
    let head: Option<super::picker_sheet::SheetHead> = header.map(|h| {
        let h = RefCell::new(Some(h));
        let head: super::picker_sheet::SheetHead =
            Rc::new(move |_close| h.borrow_mut().take().unwrap_or_else(|| runtime_core::view(Vec::new()).into_element()));
        head
    });
    let foot: Option<Rc<dyn Fn() -> Element>> = footer.map(|f| {
        let f = RefCell::new(Some(f));
        let foot: Rc<dyn Fn() -> Element> =
            Rc::new(move || f.borrow_mut().take().unwrap_or_else(|| runtime_core::view(Vec::new()).into_element()));
        foot
    });
    let rows = RefCell::new(Some(content));
    super::picker_sheet::picker_sheet_framed(test_id, on_dismiss, head, foot, move || {
        let rows = rows.borrow_mut().take().unwrap_or_default();
        vec![runtime_core::view(rows).with_style(MenuSheetRowsSheet::sheet()).into_element()]
    })
}

runtime_core::stylesheet! {
    // A sheet's rows, each the sheet's width, with no gap between them:
    // the anchored panel's column.
    MenuSheetRowsSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
        }
    }
}

// =============================================================================
// MenuItem
// =============================================================================

// Reactive-by-default: `#[props]` wraps the scalar `active` → `Reactive<bool>`
// (routes to the row style sink below). `label` is already reactive; the
// handler (`on_select`) and element slots (`leading`/`trailing`) auto-skip.
#[runtime_core::props(styles = MenuStyles)]
#[derive(IdealystSchema)]
pub struct MenuItemProps {
    /// Row label. `Reactive<String>` — static or live.
    #[schema(constraint = "reactive: static String or Signal/rx!")]
    #[prop(example = "Rename")]
    pub label: Reactive<String>,
    /// Fires when the row is chosen. Typically also closes the menu.
    pub on_select: Rc<dyn Fn()>,
    /// Optional leading element (icon, avatar).
    pub leading: Option<Element>,
    /// Optional trailing element (shortcut hint, badge), pushed right.
    pub trailing: Option<Element>,
    /// Renders the row in its highlighted/active state. `Reactive<bool>` —
    /// static or live (signal/`rx!`); the row re-styles in place.
    pub active: bool,
    /// The row can't be picked now: it is dimmed, it doesn't light under
    /// hover, focus or a dragged press, a press, drag-release or keyboard
    /// activation doesn't run `on_select`, and assistive tech reads it as
    /// disabled. It stays in place, so a menu doesn't shift as it changes.
    /// `Reactive<bool>`: a live source re-styles the row in place.
    pub disabled: bool,
    /// Optional robot/E2E test id, forwarded to the row's pressable.
    /// Inert outside a robot build.
    pub test_id: Option<&'static str>,
}

impl Default for MenuItemProps {
    fn default() -> Self {
        Self {
            label: Reactive::Static(String::new()),
            on_select: Rc::new(|| {}),
            leading: None,
            trailing: None,
            active: Reactive::Static(false),
            disabled: Reactive::Static(false),
            test_id: None,
            styles: Default::default(),
        }
    }
}

/// A menu row's label as its own styled text node.
///
/// NOT a bare `text()`: native text widgets inherit neither font size
/// nor color from the row around them, so the `body_size` on
/// the `item` slot never reached the label and every menu on iOS, Android
/// and macOS drew it at the platform default. See the `item_label` slot.
fn menu_label(label: Reactive<String>, styles: &MenuSlotStyles) -> Element {
    runtime_core::text(label)
        .with_style(MenuStyles::item_label().overridden(styles.item_label.as_ref()))
        .into_element()
}

/// Renders one selectable menu row: optional leading element, label,
/// and optional right-pushed trailing element, in a pressable.
#[component]
pub fn MenuItem(props: MenuItemProps) -> Element {
    let active = props.active.clone();
    let disabled = props.disabled.clone();
    let on_select = props.on_select.clone();

    let mut kids: Vec<Element> = Vec::with_capacity(4);
    if let Some(l) = props.leading {
        kids.push(l);
    }
    kids.push(menu_label(props.label, &props.styles));
    if let Some(tr) = props.trailing {
        kids.push(grow());
        kids.push(tr);
    }

    // Press-drag-release: a press that opened the menu (a
    // `PressActivation::Down` trigger) can be dragged onto this row and
    // released to pick it. See `press_drag`.
    //
    // The row is still mounted, and still pressable, while its menu fades
    // out: `leaving` keeps a second click that lands on it then from
    // selecting again.
    let leaving = crate::components::pop_in::leaving();
    let blocked = disabled.clone();
    let on_select: Rc<dyn Fn()> = Rc::new(move || {
        if !leaving.get() && !runtime_core::untrack(|| blocked.get()) {
            (on_select)();
        }
    });
    let row: Ref<PressableHandle> = Ref::new();
    let lit = signal(false);
    // A disabled row is never under a dragged press, nor reached by the
    // keys: it neither lights nor picks.
    let drag_off = disabled.clone();
    let rect = Rc::new(move || if runtime_core::untrack(|| drag_off.get()) { None } else { row.with(|h| h.rect()) });
    {
        let rect = rect.clone();
        follow_press(move || rect(), lit, on_select.clone());
    }
    crate::components::menu_keys::key_row(move || rect(), lit, on_select.clone());

    // A live `active` re-styles the row in place; so do the drag and a
    // live `disabled`. A disabled row never reads as active.
    let lit_off = disabled.clone();
    let dim = disabled.clone();
    let style = MenuStyles::item()
        .set(Reactive::Dynamic(Rc::new(move || {
            MenuActive::from((active.get() || lit.get()) && !lit_off.get())
        })))
        .set(Reactive::Dynamic(Rc::new(move || MenuDimmed::from(dim.get()))))
        .overridden(props.styles.item.as_ref());
    // The pressable's own disabled state is what keeps keyboard focus and
    // activation off the row and tells assistive tech.
    with_test_id!(runtime_core::pressable(kids, move || (on_select)()), props.test_id)
        .disabled(disabled)
        .with_style(style)
        .bind(row)
        .into_element()
}

// =============================================================================
// MenuLabel / MenuSeparator
// =============================================================================

// Reactive-by-default: only data field (`text`) is already `Reactive`;
// `#[props]` is a no-op here but kept for uniformity with the family.
#[runtime_core::props(styles = MenuStyles)]
#[derive(IdealystSchema)]
pub struct MenuLabelProps {
    /// Section-heading text. `Reactive<String>` — static or live.
    #[schema(constraint = "reactive: static String or Signal/rx!")]
    #[prop(example = "Actions")]
    pub text: Reactive<String>,
}
impl Default for MenuLabelProps {
    fn default() -> Self {
        Self { text: Reactive::Static(String::new()), styles: Default::default() }
    }
}

/// Renders a non-interactive section heading inside a menu panel.
#[component]
pub fn MenuLabel(props: MenuLabelProps) -> Element {
    let style = MenuStyles::label().overridden(props.styles.label.as_ref());
    ui! { text(style = style) { props.text.clone() } }
}

#[runtime_core::props(styles = MenuStyles)]
#[derive(IdealystSchema)]
pub struct MenuSeparatorProps {}
impl Default for MenuSeparatorProps {
    fn default() -> Self {
        Self { styles: Default::default() }
    }
}

/// Renders a thin horizontal divider between groups of menu rows.
#[component]
pub fn MenuSeparator(props: MenuSeparatorProps) -> Element {
    let style = MenuStyles::separator().overridden(props.styles.separator.as_ref());
    ui! { view(style = style) {} }
}

// =============================================================================
// SubMenu
// =============================================================================

/// One row in a [`SubMenu`] flyout. `MenuEntry::new(label, on_select)`
/// for a classic pick-and-close row, `MenuEntry::checkable(label,
/// checked, on_select)` for a multi-select row.
#[derive(Clone, IdealystSchema, runtime_core::Remote)]
pub struct MenuEntry {
    /// Flyout row label. `LiveValue<String>` — static or live.
    #[schema(constraint = "reactive: static String or Signal/rx!")]
    pub label: LiveValue<String>,
    /// Fires when this flyout row is chosen (also closes the flyout,
    /// unless the row is checkable).
    pub on_select: Rc<dyn Fn()>,
    /// `Some` renders a leading checkbox reflecting the value LIVE
    /// (pass a signal/`rx!` so toggles re-mark the row in place), and
    /// selecting the row does NOT close the flyout — multi-select rows
    /// keep it open for the next toggle. `None` is the classic row.
    #[schema(constraint = "reactive: static bool or Signal/rx!")]
    pub checked: Option<LiveValue<bool>>,
    /// Optional element before the label (after the checkbox of a
    /// checkable row) — an icon, a status dot. A BUILDER, not an
    /// `Element`: the flyout rebuilds its rows on every open, and an
    /// element mounts once. Set with [`MenuEntry::leading`].
    pub leading: Option<Rc<dyn Fn() -> Element>>,
    /// Optional element pushed to the row's end — a status mark, a
    /// shortcut hint. A builder for the same reason as `leading`. Set with
    /// [`MenuEntry::trailing`]. Matches [`MenuItemProps::trailing`].
    pub trailing: Option<Rc<dyn Fn() -> Element>>,
    /// Optional robot/E2E test id for this flyout row's pressable. Set it
    /// with [`MenuEntry::test_id`]. Inert outside a robot build.
    pub test_id: Option<&'static str>,
}

impl MenuEntry {
    pub fn new(label: impl Into<LiveValue<String>>, on_select: Rc<dyn Fn()>) -> Self {
        Self { label: label.into(), on_select, checked: None, leading: None, trailing: None, test_id: None }
    }

    /// A multi-select row: leading checkbox bound to `checked`, and the
    /// flyout stays open across selects.
    pub fn checkable(
        label: impl Into<LiveValue<String>>,
        checked: impl Into<LiveValue<bool>>,
        on_select: Rc<dyn Fn()>,
    ) -> Self {
        Self {
            label: label.into(),
            on_select,
            checked: Some(checked.into()),
            leading: None,
            trailing: None,
            test_id: None,
        }
    }

    /// Put an element before the label: `entry.leading(|| ui! { … })`.
    /// Built fresh each time the flyout opens.
    pub fn leading(mut self, build: impl Fn() -> Element + 'static) -> Self {
        self.leading = Some(Rc::new(build));
        self
    }

    /// Push an element to the row's end: `entry.trailing(|| ui! { … })`.
    /// Built fresh each time the flyout opens.
    pub fn trailing(mut self, build: impl Fn() -> Element + 'static) -> Self {
        self.trailing = Some(Rc::new(build));
        self
    }

    /// Give this flyout row a robot/E2E test id.
    pub fn test_id(mut self, id: &'static str) -> Self {
        self.test_id = Some(id);
        self
    }
}

/// The small checkbox glyph checkable [`MenuEntry`]s render — exported
/// so composed [`MenuItem`]s (a chip's value menu, say) can carry the
/// same mark in their `leading` slot. Reactive: pass a signal/`rx!`
/// and the mark flips in place.
///
/// The box is hidden from assistive tech: its ✓ is there unticked too, only
/// transparent, so a screen reader would read every row as ticked.
pub fn menu_checkbox(checked: impl Into<Reactive<bool>>) -> Element {
    let checked = checked.into();
    let mark_checked = checked.clone();
    let mark = runtime_core::text("✓".to_string())
        .with_style(MenuStyles::check_mark().set(mark_checked.map(MenuChecked::from)))
        .into_element();
    runtime_core::view(vec![mark])
        .with_style(MenuStyles::checkbox().set(checked.map(MenuChecked::from)))
        .a11y_hidden(true)
        .into_element()
}

// =============================================================================
// SubMenu slots
// =============================================================================

/// Context handed to a [`SubMenu`] slot builder each time the flyout opens.
#[derive(Clone)]
pub struct SubMenuSlotCx {
    /// Collapse the flyout — the same path a picked row takes. A header
    /// field's "done" action or a footer's "Add ‹what you typed›" calls it
    /// once the host-side work is finished; without it a slot has no way to
    /// reach the flyout's open state, which the component owns.
    pub dismiss: Rc<dyn Fn()>,
}

/// A pinned flyout slot ([`SubMenuProps::header`] / [`SubMenuProps::footer`]):
/// a builder invoked with a [`SubMenuSlotCx`] each time the flyout opens.
///
/// A builder rather than a plain `Element` for the same reason
/// [`SubMenuProps::items`] is data: the flyout mounts conditionally, so its
/// contents are constructed fresh on every open and an `Element` can only be
/// mounted once. Mirrors `Autocomplete`'s slots and `Modal`'s content.
/// (`Menu`'s own slots ARE plain `Element`s — its panel is built once, with
/// the caller gating the mount.)
#[derive(Clone, runtime_core::Remote)]
pub struct SubMenuSlot(Rc<dyn Fn(SubMenuSlotCx) -> Element>);

impl SubMenuSlot {
    /// Build a slot from a closure:
    /// `SubMenuSlot::new(move |cx| ui! { … })`.
    pub fn new(build: impl Fn(SubMenuSlotCx) -> Element + 'static) -> Self {
        Self(Rc::new(build))
    }

    /// Invoke the builder for one flyout-open cycle.
    fn build(&self, cx: SubMenuSlotCx) -> Element {
        (self.0)(cx)
    }
}

// =============================================================================
// SubMenu flyout: level coordination + hover-out policy
// =============================================================================

runtime_tls::thread_local! {
    /// The submenu flyout currently open on the menu level, if any.
    ///
    /// A `Menu`'s children are constructed by the CALLER before `Menu` itself
    /// runs, so a sibling `SubMenu` cannot be reached through `provide`/`inject`
    /// (there is no ancestor scope to hang the context on by the time the rows
    /// exist) — this thread-local is the level. One slot is enough because a
    /// `SubMenu`'s rows are [`MenuEntry`] data, which cannot nest another
    /// `SubMenu`: every submenu in a menu is a sibling on the same level.
    ///
    /// Hover alone cannot keep the "one open submenu at a time" invariant:
    /// hovering a sibling means the pointer LEFT this row, which collapses it,
    /// but a latching flyout ([`HoverLatch`]) deliberately stops obeying hover-out,
    /// so the invariant needs an explicit holder: opening any flyout collapses
    /// whichever one held the level.
    ///
    /// Not a signal and not world context: the claim is made from hover
    /// callbacks, which backends dispatch OUTSIDE `World::enter` (the same
    /// constraint that parks `toast.rs`'s queue handle in a thread-local).
    static OPEN_FLYOUT: RefCell<Option<OpenFlyout>> = const { RefCell::new(None) };
    static NEXT_SUBMENU_ID: Cell<u64> = const { Cell::new(0) };
}

/// The level's open flyout: who holds it, and how to collapse it.
struct OpenFlyout {
    id: u64,
    /// Liveness probe for `close`. The holder's component can unmount with
    /// its claim still standing (the parent menu was dismissed), and a stale
    /// kernel handle PANICS on write — so the closer only runs while the
    /// signal it writes is still alive.
    open: Signal<bool>,
    close: Rc<dyn Fn()>,
}

/// A fresh per-`SubMenu` identity for the level claim.
fn next_submenu_id() -> u64 {
    NEXT_SUBMENU_ID.with(|c| {
        let id = c.get();
        c.set(id + 1);
        id
    })
}

/// Make `id` the level's open flyout, collapsing whichever one held it.
/// Re-claiming for the same `id` (the pointer travelling trigger → flyout
/// re-enters `open_now`) leaves it alone.
fn claim_flyout_level(id: u64, open: Signal<bool>, close: Rc<dyn Fn()>) {
    // Swap FIRST, then close the displaced holder outside the borrow: its
    // `close` releases the level, and would otherwise both re-enter this
    // RefCell and clear the claim just made.
    let prev = OPEN_FLYOUT.with(|c| c.borrow_mut().replace(OpenFlyout { id, open, close }));
    if let Some(prev) = prev {
        if prev.id != id && prev.open.is_alive() {
            (prev.close)();
        }
    }
}

/// Whether the level's holder is open right now — the test probe for
/// "did that gesture open a flyout".
#[cfg(test)]
fn held_flyout_is_open() -> bool {
    OPEN_FLYOUT.with(|c| c.borrow().as_ref().is_some_and(|f| f.open.is_alive() && f.open.peek()))
}

/// Hand the level back, if `id` still holds it. A no-op when another submenu
/// has already claimed it — that one is open and must not be cleared.
fn release_flyout_level(id: u64) {
    OPEN_FLYOUT.with(|c| {
        let mut slot = c.borrow_mut();
        if slot.as_ref().is_some_and(|f| f.id == id) {
            *slot = None;
        }
    });
}

/// Hover-out policy for one `SubMenu`'s flyout.
///
/// A slotless flyout collapses on hover-out after the grace — the desktop
/// standard, and the only way a pointer-driven nested menu tidies itself up.
/// A flyout carrying a slot cannot afford that: a slot is exactly where a
/// search field goes, and the pointer drifting off the panel mid-typing
/// would close the box under the user.
///
/// So a SLOTTED flyout LATCHES once the pointer has actually been inside it.
/// Before that it behaves normally (hover the trigger, drift away, it
/// collapses — no stray panel left behind); after it, hover-out stops
/// closing and the flyout collapses only on a row pick, Escape / an outside
/// click, or another submenu on the level opening
/// ([`claim_flyout_level`]).
struct HoverLatch {
    /// True for a flyout with a header or footer slot.
    latching: bool,
    engaged: Cell<bool>,
}

impl HoverLatch {
    fn new(latching: bool) -> Self {
        Self { latching, engaged: Cell::new(false) }
    }

    /// The pointer reached the flyout panel itself.
    fn engage(&self) {
        self.engaged.set(true);
    }

    /// The flyout closed — drop the latch so the next open starts fresh.
    fn reset(&self) {
        self.engaged.set(false);
    }

    /// Does a hover-out still schedule the collapse?
    fn closes_on_hover_out(&self) -> bool {
        !(self.latching && self.engaged.get())
    }
}

// =============================================================================
// SubMenu
// =============================================================================

// Reactive-by-default: `label` is already reactive; `items` is declared
// `Reactive<Vec<MenuEntry>>` by hand (`#[props]` skips `Vec`, and a bare
// `Vec` snapshot can't be filtered — see the field's docs); `side` is
// structural overlay positioning, kept bare via `#[prop(static)]`; the slots
// are ELEMENT-BUILDERS (the *children* category, reactive internally via the
// slot cx), `#[prop(static)]` for the same reason as `Autocomplete`'s.
#[runtime_core::props(styles = MenuStyles)]
#[derive(IdealystSchema)]
pub struct SubMenuProps {
    /// Trigger row label.
    #[schema(constraint = "reactive: static String or Signal/rx!")]
    pub label: Reactive<String>,
    /// Flyout contents. Passed as reconstructable [`MenuEntry`] data (not
    /// composed children) because the flyout mounts conditionally — the
    /// `when`-gated builder must be able to rebuild it on each open.
    /// Selecting an entry runs its `on_select` and closes the flyout.
    ///
    /// A bare `Vec` is a snapshot taken when the flyout opens. Pass a LIVE
    /// list (`rx!(…)`) to filter the rows from a header field: the read then
    /// happens inside the flyout, so a keystroke re-renders the rows alone
    /// and leaves the panel — and the caret in the field — untouched. A
    /// `Vec` rebuilt by the caller's own scope instead would remount the
    /// whole menu on every character.
    #[schema(constraint = "reactive: static Vec<MenuEntry> or rx!")]
    pub items: Reactive<Vec<MenuEntry>>,
    /// Which side the flyout opens toward. Default `End` (right in LTR).
    // TODO(reactive-sweep): route `side` to anchored_overlay `.side()`
    // (structural positioning, not a style sink). Kept bare for now.
    #[prop(static)]
    pub side: ElementSide,
    /// Optional slot pinned ABOVE the flyout's scrolling row area — it stays
    /// put while the rows scroll under it. A search field narrowing a long
    /// `items` list is the motivating case: the flyout holds the box, the
    /// CALLER owns the query signal and feeds the survivors back through a
    /// live `items`.
    ///
    /// Built per flyout-open with a [`SubMenuSlotCx`]. A flyout with either
    /// slot set also LATCHES once the pointer has been inside it, so hover
    /// cannot collapse it under a typing user — see [`SubMenu`].
    #[prop(static)]
    pub header: Option<SubMenuSlot>,
    /// Optional slot pinned BELOW the scrolling row area — see
    /// [`SubMenuProps::header`]. Typically a "Clear" / "Add ‹what you typed›"
    /// action that must stay reachable without scrolling to the end.
    #[prop(static)]
    pub footer: Option<SubMenuSlot>,
    /// Caps the flyout's width, in pixels. Entry labels longer than the cap
    /// end in "…" on one line. `None` (the default) sizes the flyout to its
    /// longest entry.
    #[prop(static)]
    #[schema(constraint = "pixels, > 0")]
    pub max_width: Option<f32>,
    /// Optional robot/E2E test id, forwarded to the trigger row's
    /// pressable (a press opens the flyout). Each flyout row takes its own
    /// [`MenuEntry::test_id`]. Inert outside a robot build.
    pub test_id: Option<&'static str>,
}

impl Default for SubMenuProps {
    fn default() -> Self {
        Self {
            label: Reactive::Static(String::new()),
            items: Reactive::Static(Vec::new()),
            side: ElementSide::End,
            header: None,
            footer: None,
            max_width: None,
            test_id: None,
            styles: Default::default(),
        }
    }
}

/// One flyout row in a pressable: the entry's optional checkbox and
/// leading element, its label, and its optional trailing element pushed to
/// the end — the same shape as a [`MenuItem`]. A checkable row keeps the
/// flyout open — multi-select toggles stack without re-hovering (the
/// checkbox itself re-marks reactively).
fn flyout_row(entry: MenuEntry, close: Rc<dyn Fn()>, styles: &MenuSlotStyles, lit: Signal<bool>) -> Element {
    let on_select = entry.on_select;
    let keep_open = entry.checked.is_some();
    let test_id = entry.test_id;
    let mut kids: Vec<Element> = Vec::with_capacity(5);
    if let Some(c) = entry.checked {
        kids.push(menu_checkbox(c));
    }
    if let Some(build) = &entry.leading {
        kids.push(build());
    }
    kids.push(menu_label(entry.label.into(), styles));
    if let Some(build) = &entry.trailing {
        kids.push(grow());
        kids.push(build());
    }
    // Still pressable while the flyout fades out (see `MenuItem`).
    let leaving = crate::components::pop_in::leaving();
    let pick: Rc<dyn Fn()> = Rc::new(move || {
        if leaving.get() {
            return;
        }
        (on_select)();
        if !keep_open {
            (close)();
        }
    });
    // Press-drag-release reaches flyout rows too (see `press_drag`).
    let handle: Ref<PressableHandle> = Ref::new();
    follow_press(move || handle.with(|h| h.rect()), lit, pick.clone());
    crate::components::menu_keys::key_row(move || handle.with(|h| h.rect()), lit, pick.clone());
    let row = runtime_core::pressable(kids, move || (pick)());
    with_test_id!(row, test_id)
        .with_style(
            MenuStyles::item()
                .set(Reactive::Dynamic(Rc::new(move || MenuActive::from(lit.get()))))
                .overridden(styles.item.as_ref()),
        )
        .bind(handle)
        .into_element()
}

/// The flyout's rows.
///
/// A STATIC `items` builds its rows once — no effect, the shape `SubMenu`
/// always had. A LIVE one goes through `switch`, which rebuilds the rows in
/// place WITHOUT touching the panel around them; that boundary is the whole
/// reason a header search field survives the list it filters (rebuilding the
/// panel would remount the field and drop its caret and focus).
fn flyout_rows(
    items: &Reactive<Vec<MenuEntry>>,
    close: Rc<dyn Fn()>,
    styles: &MenuSlotStyles,
    keys: &Rc<KeyOpen>,
) -> Vec<Element> {
    if items.is_static() {
        return items
            .get_untracked()
            .into_iter()
            .enumerate()
            .map(|(i, e)| flyout_row(e, close.clone(), styles, keys.row_lit(i)))
            .collect();
    }
    let styles = styles.clone();
    let identity = items.clone();
    let build = items.clone();
    let keys = keys.clone();
    // idealyst-lint-disable-next-line prefer-ui-control-flow -- keyed rebuild of one shape (see `components/mod.rs`)
    vec![runtime_core::switch(
        // The row list's identity: its labels, in order. Cheap to compare,
        // and `switch`'s `PartialEq` dedup means a keystroke that doesn't
        // change the matches leaves the mounted rows alone. Reading a
        // reactive label here subscribes to it, so a label that changes
        // re-renders the list too.
        move || identity.get().iter().map(|e| e.label.get()).collect::<Vec<String>>(),
        move |_| {
            // Untracked: the identity read above is what this region tracks.
            // Re-reading the source tracked here would subscribe the region
            // twice, past its own dedup.
            let close = close.clone();
            runtime_core::fragment(
                build
                    .get_untracked()
                    .into_iter()
                    .enumerate()
                    .map(|(i, e)| flyout_row(e, close.clone(), &styles, keys.row_lit(i)))
                    .collect(),
            )
        },
    )]
}

/// The flyout's panel: the rows in the family's capped scroller, with the
/// optional slots pinned OUTSIDE it (so a header stays put while the rows
/// scroll) on a focus-preserving surface (so a row press can't blur a header
/// field mid-typing). Both come from the shared [`slotted_panel`].
///
/// Split out of the `when` builder because a reactive hole is opaque to the
/// element mirror — this is the seam the slot-pinning tests can reach.
fn flyout_panel(
    test_id: crate::testing::Id,
    items: &Reactive<Vec<MenuEntry>>,
    header: Option<&SubMenuSlot>,
    footer: Option<&SubMenuSlot>,
    max_width: Option<f32>,
    close: Rc<dyn Fn()>,
    styles: &MenuSlotStyles,
    keys: &Rc<KeyOpen>,
    back: Rc<dyn Fn()>,
) -> Element {
    let cx = SubMenuSlotCx { dismiss: close.clone() };
    let header = header.map(|s| s.build(cx.clone()));
    let footer = footer.map(|s| s.build(cx));
    crate::components::menu_panel::flyout_menu_panel(test_id, flyout_rows(items, close, styles, keys), header, footer, max_width, back)
}

/// A flyout opened from the keyboard lights its first row, so the keys carry
/// on inside it (`menu_keys`): a key open marks `pending`, and the flyout's
/// first row is built lit. Only a closed flyout can be opened by a key: an
/// open one is the topmost panel, so its menu hears no keys.
#[derive(Default)]
struct KeyOpen {
    pending: Cell<bool>,
}

impl KeyOpen {
    /// The `lit` signal for flyout row `i`.
    fn row_lit(&self, i: usize) -> Signal<bool> {
        signal(i == 0 && self.pending.replace(false))
    }
}

/// A [`SubMenu`]'s entries when its `Menu` is a phone sheet: a second sheet
/// over the menu's, headed by a back row and the `header` slot, `footer`
/// pinned at its foot. The slots take a `dismiss` that returns to the menu,
/// as a flyout's collapse it.
///
/// A second sheet rather than a pane pushed inside the menu's: the menu's
/// rows are elements the caller built, which mount once, so they cannot be
/// taken down for the pane and put back; and a reactive hide would leave
/// them in front of a screen reader.
fn submenu_sheet(
    test_id: crate::testing::Id,
    label: Reactive<String>,
    items: &Reactive<Vec<MenuEntry>>,
    header: Option<&SubMenuSlot>,
    footer: Option<&SubMenuSlot>,
    close: Rc<dyn Fn()>,
    styles: &MenuSlotStyles,
    keys: &Rc<KeyOpen>,
) -> Element {
    let cx = SubMenuSlotCx { dismiss: close.clone() };
    let head: super::picker_sheet::SheetHead = {
        let header = header.cloned();
        let cx = cx.clone();
        let styles = styles.clone();
        Rc::new(move |sheet_close| {
            let back = back_row(label.clone(), sheet_close, &styles);
            match &header {
                Some(h) => runtime_core::view(vec![back, h.build(cx.clone())])
                    .with_style(MenuSheetRowsSheet::sheet())
                    .into_element(),
                None => back,
            }
        })
    };
    let foot: Option<Rc<dyn Fn() -> Element>> = footer.cloned().map(|f| {
        let foot: Rc<dyn Fn() -> Element> = Rc::new(move || f.build(cx.clone()));
        foot
    });
    let items = items.clone();
    let styles = styles.clone();
    let rows_close = close.clone();
    let keys = keys.clone();
    super::picker_sheet::picker_sheet_framed(test_id, Some(close), Some(head), foot, move || {
        vec![runtime_core::view(flyout_rows(&items, rows_close.clone(), &styles, &keys))
            .with_style(MenuSheetRowsSheet::sheet())
            .into_element()]
    })
}

/// The back row heading a [`SubMenu`]'s sheet: ‹ and the submenu's label,
/// styled as a menu row. Pressing it returns to the menu.
fn back_row(label: Reactive<String>, back: Rc<dyn Fn()>, styles: &MenuSlotStyles) -> Element {
    let chevron = runtime_core::text(BACK_CHEVRON.to_string())
        .with_style(MenuStyles::chevron().overridden(styles.chevron.as_ref()))
        .a11y_hidden(true)
        .into_element();
    runtime_core::pressable(vec![chevron, menu_label(label, styles)], move || (back)())
        .with_style(MenuStyles::item().overridden(styles.item.as_ref()))
        .into_element()
}

/// Renders a menu row with a trailing chevron whose nested flyout opens on
/// HOVER — the desktop/web standard for nested menus. Only one submenu per
/// level is open at a time: hovering a sibling row means the pointer has LEFT
/// this one, which collapses it (after a short grace) while the sibling
/// opens, and the sibling's open also claims the level explicitly (see
/// [`claim_flyout_level`]) so a latched flyout can't outlive it. The grace
/// bridges the gap between the trigger row and its flyout so moving the
/// pointer into the flyout doesn't dismiss it. Hovering off the row/flyout
/// collapses just this submenu; the parent Menu's catcher still closes the
/// whole menu on an outside click.
///
/// # Slots
///
/// `header` / `footer` pin an element above / below the scrolling rows, the
/// same surface `Menu` offers — a search field that narrows a long `items`
/// list is the motivating case. A slotted flyout LATCHES once the pointer
/// has been inside it: hover-out stops collapsing it, because a box you are
/// typing into must not close when the pointer drifts. It then closes on a
/// row pick, on Escape / an outside click, or when another submenu on the
/// level opens. Pair a slot with a LIVE `items` (`rx!`) — a plain `Vec` is
/// snapshotted at open and no query will move it.
///
/// Touch has no hover (`on_hover` is a no-op on iOS/Android), so a press on
/// the row opens the flyout too.
///
/// # In a menu's phone sheet
///
/// When its `Menu` has opened as a bottom sheet, the row opens on a press
/// only, and its entries arrive in a second sheet over the menu's: a back
/// row (‹ and this row's label) at the top with `header` under it, `footer`
/// pinned at the bottom. The back row, the scrim, Escape and back return to
/// the menu; a plain entry runs its handler and returns too, and a
/// checkable one stays.
#[component]
pub fn SubMenu(props: SubMenuProps) -> Element {
    let test_id = props.test_id;
    let open: Signal<bool> = signal(false);
    let trigger_ref: Ref<ViewHandle> = Ref::new();
    let items = props.items;
    let side = props.side;
    let header = props.header;
    let footer = props.footer;
    let max_width = props.max_width;
    let styles = props.styles;

    // Identity for the level claim, and the hover-out policy: a flyout that
    // carries a slot latches once the pointer has been inside it.
    let level_id = next_submenu_id();
    let latch = Rc::new(HoverLatch::new(header.is_some() || footer.is_some()));

    // Where a followed pointer is (`press_drag`): over the trigger row, over
    // the flyout. STATE, where hover gives only edges — and the hover-out
    // timer needs state. A flyout that flips on a narrow screen overlaps
    // the parent menu, so a pointer leaving the row is often already inside
    // the flyout: the "entered" edge fired earlier and no later one comes
    // to cancel the timer the "left the row" edge starts.
    let dragged_over = signal(false);
    let flyout_over = signal(false);

    // The keyboard: the row's highlight among its menu's rows, and the
    // flyout's first row lit when a key opened it (`menu_keys`).
    let key_lit = signal(false);
    let keys = Rc::new(KeyOpen::default());

    // Pending hover-out close. Stored (not detached) so a re-hover of the
    // trigger OR the flyout cancels it — the "hover intent" bridge. Owned by
    // this component scope; drops (cancelling any pending close) on unmount.
    let close_task: Rc<RefCell<Option<ScheduledTask>>> = Rc::new(RefCell::new(None));

    // The one collapse path, whatever asked for it (grace timer, row pick,
    // Escape, a slot's `dismiss`, a sibling claiming the level): drop the
    // pending close, drop the latch, hand the level back, close.
    let close: Rc<dyn Fn()> = {
        let ct = close_task.clone();
        let latch = latch.clone();
        let keys = keys.clone();
        Rc::new(move || {
            if let Some(mut t) = ct.borrow_mut().take() {
                t.cancel();
            }
            keys.pending.set(false);
            latch.reset();
            release_flyout_level(level_id);
            // The flyout's rect is gone with it.
            flyout_over.set(false);
            open.set(false);
        })
    };

    // When the menu itself is switched off, the flyout goes with it: it
    // closes at that moment, so it fades out alongside its parent and its
    // rows turn inert (a flyout row's `leaving` flag is the flyout's own).
    {
        let close = close.clone();
        runtime_core::hold_on_exit(0, move || (close)());
    }

    // Whether the open surface is a sheet (the menu is a phone sheet) rather
    // than the anchored flyout. Decided by the press that opens it.
    let as_sheet = Rc::new(Cell::new(false));

    // Cancel any pending close, take the level (collapsing any other open
    // flyout), and open immediately, as a sheet or a flyout.
    let open_as = {
        let ct = close_task.clone();
        let close = close.clone();
        let as_sheet = as_sheet.clone();
        move |sheet: bool| {
            if let Some(mut t) = ct.borrow_mut().take() {
                t.cancel();
            }
            as_sheet.set(sheet);
            claim_flyout_level(level_id, open, close.clone());
            open.set(true);
        }
    };
    // Hover-in, and a held press dragged onto the row: the flyout. Never
    // while the menu is a sheet: a flyout beside a row of a full-width sheet
    // would cover the sheet, and a pointer over a phone-width window must
    // not open one by passing over the row.
    let open_now = {
        let open_as = open_as.clone();
        move || {
            if !menu_sheet_open() {
                open_as(false);
            }
        }
    };
    // Hover-out: collapse after the grace, unless re-hovered first — or
    // unless the flyout has latched (a slot is being used). A sheet ignores
    // hover: the pointer leaving the row underneath it is not leaving the
    // sheet.
    let schedule_close = {
        let ct = close_task.clone();
        let latch = latch.clone();
        let close = close.clone();
        let as_sheet = as_sheet.clone();
        move || {
            if as_sheet.get() || !latch.closes_on_hover_out() {
                return;
            }
            if let Some(mut t) = ct.borrow_mut().take() {
                t.cancel();
            }
            let close = close.clone();
            let task = after_ms(SUBMENU_HOVER_GRACE_MS, move || {
                // Still over the row or the flyout: this leave was one
                // half of a move between them, not the pointer going away.
                if !(dragged_over.get() || flyout_over.get()) {
                    (close)();
                }
            });
            *ct.borrow_mut() = Some(task);
        }
    };

    // Trigger row — two nodes, one row. The OUTER view tracks hover
    // (`on_hover` is a view-only channel) and anchors the flyout; the INNER
    // pressable, styled like a menu row, opens it on press. The chevron
    // marks it as expandable; `active` highlights it while its flyout is
    // open.
    //
    // Hover is the desktop nested-menu standard. Press is what a finger
    // has: a hover-only row is dead on iOS and Android — and any touch
    // surface too wide for an app to swap the menu out. It is also what a
    // keyboard activates. A press only ever OPENS: on a pointer the row is already
    // open by the time it is clicked, and macOS does not collapse a
    // submenu for clicking its row either. Closing stays with hover-out,
    // Escape, a pick, and the outside catcher.
    let chevron = runtime_core::text(CHEVRON.to_string())
        .with_style(MenuStyles::chevron().overridden(styles.chevron.as_ref()))
        .a11y_hidden(true)
        .into_element();
    let label_node = menu_label(props.label.clone(), &styles);
    let trigger = {
        let open_now = open_now.clone();
        let schedule_close = schedule_close.clone();
        // A press opens the sheet while the menu is one, the flyout otherwise.
        let press_open = {
            let open_as = open_as.clone();
            move || open_as(menu_sheet_open())
        };
        // A press dragged onto the row opens the flyout as hovering does:
        // while a press is held the row gets no hover of its own (the
        // press belongs to the control that took it — see `press_drag`).
        // Releasing on the row opens it too, as a press on it does.
        let row_handle: Ref<PressableHandle> = Ref::new();
        // ArrowRight, Enter or Space on the highlighted row opens it as a
        // press does, and lights the flyout's first row.
        {
            let open_as = open_as.clone();
            let keys = keys.clone();
            let key_open: Rc<dyn Fn()> = Rc::new(move || {
                keys.pending.set(true);
                open_as(menu_sheet_open());
            });
            crate::components::menu_keys::key_submenu_row(move || row_handle.with(|h| h.rect()), key_lit, key_open);
        }
        // A release ON the row ends the drag with the pointer still there:
        // it must not read as the pointer leaving, or the flyout it just
        // opened would collapse after the hover grace.
        let released_here = Rc::new(std::cell::Cell::new(false));
        {
            let open_now = open_now.clone();
            let released_here = released_here.clone();
            follow_press(
                move || row_handle.with(|h| h.rect()),
                dragged_over,
                Rc::new(move || {
                    released_here.set(true);
                    open_now();
                }),
            );
        }
        {
            let open_now = open_now.clone();
            let schedule_close = schedule_close.clone();
            // Only a CHANGE is the pointer crossing the row's edge.
            let was_over = std::cell::Cell::new(false);
            runtime_core::effect!({
                let over = dragged_over.get();
                if was_over.replace(over) != over {
                    if over {
                        open_now();
                    } else if !released_here.replace(false) {
                        schedule_close();
                    }
                }
            });
        }
        let row = runtime_core::pressable(vec![label_node, grow(), chevron], move || press_open());
        let row = with_test_id!(row, props.test_id)
            .with_style(
                MenuStyles::item()
                    .set(Reactive::Dynamic(Rc::new(move || MenuActive::from(open.get() || key_lit.get()))))
                    .overridden(styles.item.as_ref()),
            )
            .bind(row_handle)
            .into_element();
        runtime_core::view(vec![row])
            .on_hover(move |entering| {
                if entering {
                    open_now();
                } else {
                    schedule_close();
                }
            })
            .bind(trigger_ref)
            .into_element()
    };

    // Flyout — rebuilt from `items` each time it opens. Its panel ALSO tracks
    // hover so the pointer can travel from the trigger into it (and dwell
    // there) without the grace timer collapsing it; reaching the panel is
    // also what engages a slotted flyout's latch.
    let build_flyout = {
        let items = items.clone();
        let header = header.clone();
        let footer = footer.clone();
        let close = close.clone();
        let latch = latch.clone();
        let open_now = open_now.clone();
        let schedule_close = schedule_close.clone();
        let label = props.label.clone();
        let keys = keys.clone();
        // ArrowLeft or Escape in the flyout: close it, and the highlight is
        // back on this row whichever way the flyout was opened.
        let back: Rc<dyn Fn()> = {
            let close = close.clone();
            Rc::new(move || {
                (close)();
                key_lit.set(true);
            })
        };
        move || {
            if as_sheet.get() {
                return submenu_sheet(test_id, label.clone(), &items, header.as_ref(), footer.as_ref(), close.clone(), &styles, &keys);
            }
            let panel = flyout_panel(
                test_id,
                &items,
                header.as_ref(),
                footer.as_ref(),
                max_width,
                close.clone(),
                &styles,
                &keys,
                back.clone(),
            );
            let on_enter = open_now.clone();
            let on_leave = schedule_close.clone();
            let latch = latch.clone();
            // Entering / leaving the flyout, from either source: the
            // view's own hover, or — while a press is held, when no view
            // gets hover — the pointer followed app-wide (`press_drag`).
            let crossing: Rc<dyn Fn(bool)> = Rc::new(move |entering| {
                if entering {
                    latch.engage();
                    on_enter();
                } else {
                    on_leave();
                }
            });
            let area: Ref<ViewHandle> = Ref::new();
            follow_pointer_over(move || area.with(|h| h.absolute_frame()).flatten(), flyout_over);
            {
                let crossing = crossing.clone();
                let was_over = std::cell::Cell::new(false);
                runtime_core::effect!({
                    let over = flyout_over.get();
                    if was_over.replace(over) != over {
                        crossing(over);
                    }
                });
            }
            let panel_view = runtime_core::view(vec![panel])
                .on_hover(move |entering| crossing(entering))
                .bind(area)
                .into_element();
            // Escape: like ArrowLeft, back to the row.
            let dismiss = back.clone();
            runtime_core::anchored_overlay(AnchorTarget::from(trigger_ref), vec![panel_view])
                .side(side)
                .align(ElementAlign::Start)
                .offset(2.0)
                .backdrop(BackdropMode::None)
                .trap_focus(false)
                .on_dismiss(move || (dismiss)())
                .into_element()
        }
    };


    ui! {
        view {
            trigger
            if open.get() {
                build_flyout()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, P};
    use idea_theme::testing::with_test_world;
    use runtime_core::primitives::portal::{PortalTarget, ViewportPlacement};
    use runtime_core::{Length, Ref, Tokenized};

    // (ViewHandle is the module's anchor handle type; any anchorable Ref works
    // as a Menu target here.)

    /// Regression: a Menu dismisses on OUTSIDE CLICK, not just Escape /
    /// item-select. Like `Popover`, it composes a FULLSCREEN transparent
    /// catcher (a viewport-sized `overlay()` portal whose backdrop is a
    /// `Pressable` wired to `on_dismiss`) BEHIND the anchored panel. Menu used
    /// to be a lone `anchored_overlay(BackdropMode::None)` with no catcher, so
    /// clicking away never closed it. If a refactor drops the catcher (or
    /// shrinks it from FullScreen), click-away silently disappears again.
    #[test]
    fn menu_has_fullscreen_catcher_behind_panel() {
        with_test_world(|| {
            let trigger: Ref<ViewHandle> = Ref::new();
            let el = Menu(MenuProps {
                target: Some(AnchorTarget::from(trigger)),
                children: vec![runtime_core::text("Item".to_string()).into_element()],
                ..Default::default()
            });

            // Menu = a View wrapping [catcher, anchored panel].
            let mut kids = match classify(el) {
                P::View { children, .. } => children,
                _ => panic!("a targeted Menu must wrap [catcher, anchored] in a View"),
            };
            assert_eq!(kids.len(), 2, "Menu = fullscreen catcher + anchored panel");

            // child[0]: fullscreen catcher portal with a tap-catching backdrop.
            match crate::test_support::portals(kids.remove(0)).remove(0) {
                P::Portal { mut children, target, .. } => {
                    assert!(
                        matches!(target, PortalTarget::Viewport(ViewportPlacement::FullScreen)),
                        "the catcher must be a FULLSCREEN viewport portal"
                    );
                    assert!(
                        !children.is_empty()
                            && matches!(classify(children.remove(0)), P::Pressable { .. }),
                        "the catcher's first child must be the backdrop Pressable"
                    );
                }
                _ => panic!("Menu's first child must be the fullscreen catcher Portal"),
            }

            // child[1]: the anchored panel portal.
            assert!(
                matches!(classify(kids.remove(0)), P::Portal { .. }),
                "Menu's second child must be the anchored panel Portal"
            );
    });
    }

    /// A `Menu`'s `header`/`footer` slots must reach the panel PINNED — direct
    /// panel children around the scrolling row area, not inside it — so a
    /// search field stays on screen while a long option list scrolls under it.
    /// This is the whole point of the slots; if a refactor routes `Menu` back
    /// through the slotless panel the header silently disappears.
    #[test]
    fn menu_slots_reach_the_panel_pinned_around_the_scroller() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());

            let trigger: Ref<ViewHandle> = Ref::new();
            let el = Menu(MenuProps {
                target: Some(AnchorTarget::from(trigger)),
                children: vec![runtime_core::text("Row".to_string()).into_element()],
                header: Some(runtime_core::text("Search".to_string()).into_element()),
                footer: Some(runtime_core::text("Clear".to_string()).into_element()),
                ..Default::default()
            });

            // Menu = View[catcher, anchored panel portal]; the panel is the
            // portal's child.
            let mut kids = match classify(el) {
                P::View { children, .. } => children,
                _ => panic!("a targeted Menu must wrap [catcher, anchored] in a View"),
            };
            let anchored = kids.remove(1);
            let mut portal_kids = match classify(anchored) {
                P::Portal { children, .. } => children,
                _ => panic!("Menu's second child must be the anchored panel Portal"),
            };
            // The portal's child is `anchored_overlay`'s positioning wrapper;
            // the SelectMenu panel is inside it.
            let mut positioned = match classify(portal_kids.remove(0)) {
                P::View { children, .. } => children,
                _ => panic!("the anchored portal's child is the positioning wrapper View"),
            };
            assert_eq!(positioned.len(), 1, "the positioner wraps the panel alone");
            let P::View { preserves_focus, mut children, .. } = classify(positioned.remove(0))
            else {
                panic!("the positioner's child is the SelectMenu panel View");
            };
            assert!(
                preserves_focus,
                "a slotted menu preserves focus so a row press can't blur the header field"
            );
            assert_eq!(children.len(), 3, "panel children are [header, scroller, footer]");
            match classify(children.remove(0)) {
                P::Text { text, .. } => assert_eq!(text.as_deref(), Some("Search")),
                _ => panic!("the header slot is pinned as the panel's first child"),
            }
            assert!(
                matches!(classify(children.remove(0)), P::ScrollView { .. }),
                "the rows still scroll between the pinned slots"
            );
            match classify(children.remove(0)) {
                P::Text { text, .. } => assert_eq!(text.as_deref(), Some("Clear")),
                _ => panic!("the footer slot is pinned as the panel's last child"),
            }
    });
    }

    /// Regression: neither portal a Menu builds may trap focus. The catcher
    /// comes from `overlay()`, whose trap defaults ON, and a trapping EMPTY
    /// portal bounces focus out of its SIBLING — so any focusable content on
    /// the panel (a search box, an input row) took the press and instantly
    /// lost focus. See `popover::dismiss_catcher`.
    #[test]
    fn regression_neither_menu_portal_traps_focus() {
        with_test_world(|| {
            let trigger: Ref<ViewHandle> = Ref::new();
            let el = Menu(MenuProps {
                target: Some(AnchorTarget::from(trigger)),
                children: vec![runtime_core::text("Item".to_string()).into_element()],
                ..Default::default()
            });
            let kids = match classify(el) {
                P::View { children, .. } => children,
                _ => panic!("a targeted Menu must wrap [catcher, anchored] in a View"),
            };
            for (i, portal) in kids.into_iter().flat_map(crate::test_support::portals).enumerate() {
                match portal {
                    P::Portal { trap_focus, .. } => assert!(
                        !trap_focus,
                        "Menu portal {i} traps focus — focusable panel content becomes untypable"
                    ),
                    _ => panic!("both of a Menu's children must be Portals"),
                }
            }
    });
    }

    // =========================================================================
    // SubMenu slots
    // =========================================================================

    /// A `SubMenu`'s `header`/`footer` slots must reach the flyout panel
    /// PINNED — direct panel children around the scrolling row area — and the
    /// panel must preserve focus, exactly as `Menu`'s do. That pair is what
    /// makes a search field on a flyout usable: it stays on screen while the
    /// rows it filters scroll under it, and a row press doesn't blur it. If a
    /// refactor routes the flyout back through the slotless panel the header
    /// silently disappears.
    #[test]
    fn submenu_slots_reach_the_flyout_panel_pinned_around_the_scroller() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());

            let noop: Rc<dyn Fn()> = Rc::new(|| {});
            let items = Reactive::Static(vec![MenuEntry::new("Inbox", noop.clone())]);
            let panel = flyout_panel(
                None,
                &items,
                Some(&SubMenuSlot::new(|_cx| {
                    runtime_core::text("Search".to_string()).into_element()
                })),
                Some(&SubMenuSlot::new(|_cx| {
                    runtime_core::text("Clear".to_string()).into_element()
                })),
                None,
                noop,
                &MenuSlotStyles::default(),
                &Rc::default(),
                Rc::new(|| {}),
            );

            let P::View { preserves_focus, mut children, .. } = classify(panel) else {
                panic!("the flyout panel is a View (the SelectMenu surface)");
            };
            assert!(
                preserves_focus,
                "a slotted flyout preserves focus so a row press can't blur the header field"
            );
            assert_eq!(children.len(), 3, "panel children are [header, scroller, footer]");
            match classify(children.remove(0)) {
                P::Text { text, .. } => assert_eq!(text.as_deref(), Some("Search")),
                _ => panic!("the header slot is pinned as the panel's first child"),
            }
            assert!(
                matches!(classify(children.remove(0)), P::ScrollView { .. }),
                "the rows still scroll between the pinned slots"
            );
            match classify(children.remove(0)) {
                P::Text { text, .. } => assert_eq!(text.as_deref(), Some("Clear")),
                _ => panic!("the footer slot is pinned as the panel's last child"),
            }
    });
    }

    /// A slotless flyout is byte-for-byte what it always was: one scroller
    /// child, no focus-preservation. The slots are additive — `SubMenu`'s
    /// existing hover-only behaviour must not pick up a focus mark it never
    /// had.
    #[test]
    fn a_slotless_flyout_panel_is_unchanged() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());

            let noop: Rc<dyn Fn()> = Rc::new(|| {});
            let items = Reactive::Static(vec![MenuEntry::new("Inbox", noop.clone())]);
            let panel =
                flyout_panel(None, &items, None, None, None, noop, &MenuSlotStyles::default(), &Rc::default(), Rc::new(|| {}));

            let P::View { preserves_focus, children, .. } = classify(panel) else {
                panic!("the flyout panel is a View (the SelectMenu surface)");
            };
            assert!(!preserves_focus, "a slotless flyout keeps its original focus behaviour");
            assert_eq!(children.len(), 1, "the panel holds a single scroller child");
    });
    }

    /// A slot builder gets a `dismiss` that actually collapses the flyout.
    /// Without it a slot can't reach the open state (the component owns it),
    /// so an "Add ‹query›" footer would leave the flyout hanging open after
    /// doing its work.
    #[test]
    fn a_slot_builder_receives_a_dismiss_that_closes_the_flyout() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());

            let closed = Rc::new(Cell::new(false));
            let flag = closed.clone();
            let close: Rc<dyn Fn()> = Rc::new(move || flag.set(true));
            let items: Reactive<Vec<MenuEntry>> = Reactive::Static(Vec::new());
            let panel = flyout_panel(
                None,
                &items,
                None,
                Some(&SubMenuSlot::new(|cx| {
                    let dismiss = cx.dismiss.clone();
                    runtime_core::pressable(
                        vec![runtime_core::text("Add".to_string()).into_element()],
                        move || (dismiss)(),
                    )
                    .into_element()
                })),
                None,
                close,
                &MenuSlotStyles::default(),
                &Rc::default(),
                Rc::new(|| {}),
            );

            let P::View { mut children, .. } = classify(panel) else {
                panic!("the flyout panel is a View");
            };
            let footer = children.remove(1);
            let P::Pressable { on_click, .. } = classify(footer) else {
                panic!("the footer slot built a pressable");
            };
            assert!(!closed.get(), "building the slot must not close anything");
            (on_click)();
            assert!(closed.get(), "the slot's `cx.dismiss` collapses the flyout");
    });
    }

    /// The point of a live `items`: the read must happen INSIDE the flyout's
    /// reactive region, not at build time. A snapshot taken while building
    /// the rows can never move again, so a header field would filter nothing
    /// — the bug this guards. A STATIC list keeps the original build-once
    /// shape (no reactive hole, no effect).
    #[test]
    fn a_live_items_list_is_read_inside_a_reactive_region_not_snapshotted() {
        with_test_world(|| {
            let noop: Rc<dyn Fn()> = Rc::new(|| {});

            let reads = Rc::new(Cell::new(0));
            let counted = reads.clone();
            let entry = noop.clone();
            let live: Reactive<Vec<MenuEntry>> = Reactive::derive(move || {
                counted.set(counted.get() + 1);
                vec![MenuEntry::new("Inbox", entry.clone())]
            });
            let rows = flyout_rows(&live, noop.clone(), &MenuSlotStyles::default(), &Rc::default());
            assert_eq!(rows.len(), 1, "a live list contributes one reactive region");
            assert!(
                matches!(classify(rows.into_iter().next().expect("one region")), P::Other(_)),
                "the rows sit in a reactive hole, so a keystroke re-renders them alone"
            );
            assert_eq!(
                reads.get(),
                0,
                "the list must not be read while building — that would freeze the rows"
            );

            let stat = Reactive::Static(vec![
                MenuEntry::new("Inbox", noop.clone()),
                MenuEntry::new("Archive", noop.clone()),
            ]);
            let rows = flyout_rows(&stat, noop, &MenuSlotStyles::default(), &Rc::default());
            assert_eq!(rows.len(), 2, "a static list still builds its rows directly");
    });
    }

    /// Picking a plain row closes the flyout; picking a CHECKABLE one does
    /// not — multi-select toggles stack without re-hovering.
    #[test]
    fn a_checkable_row_keeps_the_flyout_open_and_a_plain_row_closes_it() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());

            let closed = Rc::new(Cell::new(false));
            let flag = closed.clone();
            let close: Rc<dyn Fn()> = Rc::new(move || flag.set(true));
            let noop: Rc<dyn Fn()> = Rc::new(|| {});

            let P::Pressable { on_click, .. } =
                classify(flyout_row(MenuEntry::checkable("Starred", true, noop.clone()), close.clone(), &MenuSlotStyles::default(), signal(false)))
            else {
                panic!("a flyout row is a pressable");
            };
            (on_click)();
            assert!(!closed.get(), "a checkable row keeps the flyout open for the next toggle");

            let P::Pressable { on_click, .. } =
                classify(flyout_row(MenuEntry::new("Inbox", noop), close, &MenuSlotStyles::default(), signal(false)))
            else {
                panic!("a flyout row is a pressable");
            };
            (on_click)();
            assert!(closed.get(), "a plain row closes the flyout after running its handler");
    });
    }

    /// Regression: a `SubMenu`'s trigger row opens on PRESS as well as on
    /// hover. It was a hover-only view, so on a touch surface — every phone
    /// and tablet — the chevron row did nothing at all: the app-side sheet
    /// that replaced the menu on phones was the only place a flyout's
    /// contents could be reached, and a tablet had not even that.
    ///
    /// The shape is load-bearing: the hover stays on an OUTER view (the
    /// only node kind with the channel, and the one the flyout anchors to)
    /// and the press lives on the row inside it. Pressing claims the level
    /// and opens; a second press does not close — closing is hover-out,
    /// Escape, a pick, or the catcher, exactly as before.
    #[test]
    fn a_submenu_trigger_opens_on_press_as_well_as_hover() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            OPEN_FLYOUT.with(|c| *c.borrow_mut() = None);

            let noop: Rc<dyn Fn()> = Rc::new(|| {});
            let el = SubMenu(SubMenuProps {
                label: Reactive::Static("More".to_string()),
                items: Reactive::Static(vec![MenuEntry::new("Inbox", noop)]),
                ..Default::default()
            });

            let mut kids = match classify(el) {
                P::View { children, .. } => children,
                _ => panic!("SubMenu = a View wrapping [trigger, flyout]"),
            };
            let P::View { on_hover, ref_fill, mut children, .. } = classify(kids.remove(0)) else {
                panic!("the trigger is a hover-tracking View");
            };
            assert!(on_hover, "the outer view keeps the hover channel");
            assert!(ref_fill, "the outer view is what the flyout anchors to");
            let P::Pressable { on_click, .. } = classify(children.remove(0)) else {
                panic!("the row inside the trigger is a Pressable — the press path");
            };

            assert!(!held_flyout_is_open(), "nothing is open before the press");
            (on_click)();
            idea_theme::testing::commit();
            assert!(held_flyout_is_open(), "a press claims the level and opens the flyout");
            (on_click)();
            idea_theme::testing::commit();
            assert!(held_flyout_is_open(), "a second press does not toggle it closed");
        });
    }

    // =========================================================================
    // SubMenu hover-out policy + level coordination
    // =========================================================================

    /// A SLOTLESS flyout always collapses on hover-out — the desktop
    /// standard, and the only way a pointer-driven nested menu tidies itself
    /// up. Entering the panel must not make it sticky.
    #[test]
    fn a_slotless_flyout_always_collapses_on_hover_out() {
        let latch = HoverLatch::new(false);
        assert!(latch.closes_on_hover_out());
        latch.engage();
        assert!(latch.closes_on_hover_out(), "no slot, no latch — hover still rules");
    }

    /// Regression: a slotted flyout must stop collapsing on hover-out once
    /// the pointer has been inside it. Without the latch, a search field in
    /// the header closes under the user the moment the pointer drifts off the
    /// panel mid-typing — the reason SubMenu had no slots at all before.
    /// Before the pointer ever reaches the flyout it still auto-collapses, so
    /// merely brushing the trigger leaves no stray panel behind; and a close
    /// resets the latch, so the next open starts fresh.
    #[test]
    fn regression_a_slotted_flyout_latches_once_the_pointer_reaches_it() {
        let latch = HoverLatch::new(true);
        assert!(
            latch.closes_on_hover_out(),
            "brushing the trigger without reaching the flyout still collapses it"
        );
        latch.engage();
        assert!(
            !latch.closes_on_hover_out(),
            "a pointer that drifts off the panel must not close the box being typed in"
        );
        latch.reset();
        assert!(latch.closes_on_hover_out(), "closing drops the latch for the next open");
    }

    /// Only one submenu per level is open at a time. Hover alone can't carry
    /// that (hovering a sibling means the pointer LEFT this row), because a
    /// latched flyout ignores hover-out — so opening any flyout must
    /// explicitly collapse whichever one held the level, or two panels
    /// overlap.
    #[test]
    fn opening_a_flyout_collapses_the_one_that_held_the_level() {
        with_test_world(|| {
            let first_closed = Rc::new(Cell::new(0));
            let second_closed = Rc::new(Cell::new(0));
            let a = first_closed.clone();
            let b = second_closed.clone();
            let first: Rc<dyn Fn()> = Rc::new(move || a.set(a.get() + 1));
            let second: Rc<dyn Fn()> = Rc::new(move || b.set(b.get() + 1));
            let open_a = signal(true);
            let open_b = signal(true);

            claim_flyout_level(1, open_a, first.clone());
            assert_eq!(first_closed.get(), 0, "the first claim closes nothing");

            // Re-hovering the same submenu (trigger → flyout) re-claims: it
            // must not close itself.
            claim_flyout_level(1, open_a, first.clone());
            assert_eq!(first_closed.get(), 0, "re-claiming for the same submenu is a no-op");

            claim_flyout_level(2, open_b, second);
            assert_eq!(first_closed.get(), 1, "a sibling opening collapses the held flyout");
            assert_eq!(second_closed.get(), 0);

            // The displaced submenu releasing (its own close path ran) must
            // not clear the level the sibling now holds.
            release_flyout_level(1);
            claim_flyout_level(3, signal(true), Rc::new(|| {}));
            assert_eq!(second_closed.get(), 1, "the level still named the sibling");

            release_flyout_level(3);
            claim_flyout_level(4, signal(true), Rc::new(|| {}));
            assert_eq!(
                second_closed.get(),
                1,
                "a released level holds nobody — the next open closes nothing"
            );
    });
    }

    /// A menu row's label carries its OWN type size.
    ///
    /// Native text widgets inherit neither font size nor color from the
    /// view around them — the gap `Tabs` documents for its own labels —
    /// so the `body_size` on `MenuItemRow` never reached a bare `text()`
    /// label, and every menu on iOS/Android/macOS drew it at the
    /// platform default: a third too large against a 13.5px body. Web
    /// inherits through the cascade, which is why it went unseen.
    ///
    /// It showed the moment a menu sat beside anything else — the filter
    /// panel's dimension rows towered over the column switches in the
    /// pane next to them (measured 38px of ink against 29px on an
    /// iPhone 17 Pro Max).
    ///
    /// Asserting the LABEL node's own resolved size, not the row's, is
    /// what makes this a valid regression test.
    #[test]
    fn regression_menu_labels_carry_their_own_type_size() {
        with_test_world(|| {
            let row = MenuItem(MenuItemProps {
                label: Reactive::Static("Rotation".to_string()),
                ..Default::default()
            });
            let label = match classify(row) {
                P::Pressable { mut children, .. } => children.remove(0),
                _ => panic!("a menu row is a Pressable"),
            };
            let style = match classify(label) {
                P::Text { style, .. } => style.expect("the label node carries a style"),
                _ => panic!("a menu row's label is a Text node"),
            };
            let rules = style.resolve();
            let want = runtime_core::resolve_style(&MenuStyles::item().into_style_application())
                .font_size
                .as_ref()
                .map(|t| t.resolve())
                .expect("the row states a font size");
            assert_eq!(
                rules.font_size.as_ref().map(|t| t.resolve()),
                Some(want),
                "the label must state the ROW's size on its own node"
            );
            assert!(
                rules.color.is_some(),
                "and its color, for the same reason native ignores the row's"
            );
        });
    }

    fn text_of(el: Element) -> Option<String> {
        match classify(el) {
            P::Text { text, .. } => text,
            _ => None,
        }
    }

    /// Regression (CrewForge, idea-ui 8.0.0): a SubMenu flyout grew to its
    /// longest entry — ~830px for a filter of long automation names — with
    /// no way to cap it. `max_width` reaches the flyout panel's style.
    #[test]
    fn regression_submenu_flyout_panel_caps_its_width() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            let noop: Rc<dyn Fn()> = Rc::new(|| {});
            let items = Reactive::Static(vec![MenuEntry::new("Inbox", noop.clone())]);
            let panel_max = |max_width| {
                let P::View { style, .. } =
                    classify(flyout_panel(
                        None,
                        &items,
                        None,
                        None,
                        max_width,
                        noop.clone(),
                        &MenuSlotStyles::default(),
                        &Rc::default(),
                        Rc::new(|| {}),
                    ))
                else {
                    panic!("the flyout panel is a View");
                };
                style.expect("the panel is styled").resolve().max_width.clone()
            };
            assert_eq!(
                panel_max(Some(320.0)),
                Some(Tokenized::Literal(Length::Px(320.0))),
                "a capped flyout carries the cap"
            );
            assert_eq!(panel_max(None), None, "an uncapped flyout sizes to its longest row");
        });
    }

    /// Regression (same report): a data-driven `MenuEntry` couldn't carry a
    /// status mark the way a `MenuItem` can. Its leading and trailing
    /// builders render around the label, the trailing one pushed to the end
    /// past a spacer, after a checkable row's checkbox.
    #[test]
    fn regression_menu_entry_renders_leading_and_trailing_around_its_label() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            let noop: Rc<dyn Fn()> = Rc::new(|| {});
            let entry = MenuEntry::checkable("Daily report", false, noop.clone())
                .leading(|| runtime_core::text("L".to_string()).into_element())
                .trailing(|| runtime_core::text("Active".to_string()).into_element());
            let P::Pressable { children, .. } = classify(flyout_row(entry, noop, &MenuSlotStyles::default(), signal(false))) else {
                panic!("a flyout row is a Pressable");
            };
            assert_eq!(children.len(), 5, "checkbox, leading, label, spacer, trailing");
            let mut kids = children.into_iter();
            assert!(matches!(classify(kids.next().unwrap()), P::View { .. }), "checkbox first");
            assert_eq!(text_of(kids.next().unwrap()).as_deref(), Some("L"), "then leading");
            assert_eq!(text_of(kids.next().unwrap()).as_deref(), Some("Daily report"));
            assert!(matches!(classify(kids.next().unwrap()), P::View { .. }), "spacer");
            assert_eq!(text_of(kids.next().unwrap()).as_deref(), Some("Active"), "trailing last");
        });
    }

    /// Regression (#4395): once TalkBack could read text, it read "✓" on an
    /// unticked row, whose mark is drawn transparent and is still there.
    #[test]
    fn regression_4395_menu_checkbox_mark_is_hidden_from_assistive_tech() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            for checked in [false, true] {
                let P::View { accessibility, .. } = classify(menu_checkbox(checked)) else {
                    panic!("the box is a View");
                };
                assert!(accessibility.hidden, "checked = {checked}");
            }
        });
    }

    /// Regression (#4395): the submenu sheet's back row was read "‹, Filter".
    #[test]
    fn regression_4395_back_row_chevron_is_hidden_from_assistive_tech() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            let row = back_row(Reactive::Static("Filter".into()), Rc::new(|| {}), &MenuSlotStyles::default());
            let texts: Vec<(Option<String>, bool)> = classify(row)
                .children()
                .into_iter()
                .map(|c| match classify(c) {
                    P::Text { text, accessibility, .. } => (text, accessibility.hidden),
                    _ => panic!("the back row holds texts"),
                })
                .collect();
            assert_eq!(texts, vec![(Some(BACK_CHEVRON.to_string()), true), (Some("Filter".to_string()), false)]);
        });
    }

    /// The builders are rebuilt per flyout open, so a cloned entry (the
    /// flyout's copy) builds its own fresh elements.
    #[test]
    fn menu_entry_slots_survive_clone() {
        with_test_world(|| {
            let noop: Rc<dyn Fn()> = Rc::new(|| {});
            let entry = MenuEntry::new("Row", noop)
                .trailing(|| runtime_core::text("Mark".to_string()).into_element());
            let copy = entry.clone();
            let build = copy.trailing.expect("the clone keeps its trailing builder");
            assert_eq!(text_of(build()).as_deref(), Some("Mark"));
            assert_eq!(text_of(build()).as_deref(), Some("Mark"), "and builds again");
        });
    }

    /// Menu labels are one line: a label wider than a capped panel ends in
    /// "…" instead of wrapping (the layout half is
    /// `tests/menu_capped_row_layout.rs`).
    #[test]
    fn menu_labels_are_single_line() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            let P::Text { style, .. } = classify(menu_label(Reactive::Static("x".into()), &MenuSlotStyles::default())) else {
                panic!("a menu label is a Text");
            };
            assert_eq!(style.expect("styled").resolve().max_lines, Some(1));
        });
    }
}
