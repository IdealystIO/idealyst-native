//! [`AppFrame`] — the app's sidebar and the screen beside it — with the
//! [`SidebarState`] they share, the [`SidebarItem`]s the sidebar holds
//! and the [`SidebarToggle`] a screen's header works it with.

use std::rc::Rc;

use icons_lucide::{MENU, PANEL_LEFT_CLOSE, PANEL_LEFT_OPEN};
use idea_theme::extensible::with_idea_theme;
use idea_ui::{
    tone, typography_kind, variant, ElementSide, Icon, IconButton, ListItemActive, ListItemInteractive, ListItemStyles,
    SurfaceColor, Tag, TagSize, TagVariant, ToneRef, Tooltip, Typography,
};
use idea_ui_nav::{AppShell, DrawerMotion, SIDEBAR_SLIDE_MS};
use runtime_core::{
    accessibility::{AccessibilityTraits, Role},
    component, derived, rx, signal, stylesheet, ui, AlignItems, Breakpoint, ChildList, Easing, Element,
    FlexDirection, IconData, IdealystSchema, JustifyContent, Length, LiveValue, Overflow, Position, Reactive,
    Shadow, Signal, SlotOverride, StyleRules, Tokenized, Transition, ViewHandle,
};

use crate::split_resize::{drawn_width, measure_split, HandleSeat, ResizeHandle, SplitResize};
use crate::width::{form_factor, FormFactor};

/// The sidebar's width, open or as a drawer.
pub const SIDEBAR_WIDTH: f32 = 264.0;

/// The widest a reader drags the sidebar, where the app's
/// [`SplitResize::max`] does not say.
pub const SIDEBAR_RESIZE_MAX: f32 = 480.0;

/// The sidebar's width collapsed to icons.
pub const SIDEBAR_RAIL_WIDTH: f32 = 56.0;

/// The inset a sidebar's content takes from the sidebar's edges for its
/// items' glyphs to stand in the middle of the rail: idea-ui's `sm`
/// step (`StackPadding::Sm`).
pub const SIDEBAR_INSET: f32 = 8.0;

/// A [`SidebarItem`]'s side padding: what centres its glyph in a rail
/// [`SIDEBAR_RAIL_WIDTH`] wide whose content is inset by
/// [`SIDEBAR_INSET`].
pub const SIDEBAR_ITEM_PAD: f32 = (SIDEBAR_RAIL_WIDTH - 2.0 * SIDEBAR_INSET - ITEM_ICON_PX) / 2.0;

/// A sidebar item's glyph beside its label, in px.
const ITEM_ICON_PX: f32 = 18.0;

/// The dot a count puts on a rail item, across, in px.
const RAIL_DOT_PX: f32 = 8.0;

/// What a pinned sidebar becomes when it is collapsed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, IdealystSchema)]
pub enum SidebarCollapse {
    /// It does not collapse: on a desktop the sidebar is always open.
    #[default]
    Off,
    /// It goes away, and the screen takes its room.
    Hidden,
    /// It narrows to a rail of its items' icons.
    Icons,
}

/// The sidebar's state, shared by the [`AppFrame`] that draws it, the
/// [`SidebarItem`]s in it and the [`SidebarToggle`] in a screen's
/// header. The app makes one and hands it to all three. Passed down
/// rather than looked up, because the sidebar's content is built before
/// the frame around it. `Copy`: signals and a choice.
///
/// It has two states, open and collapsed, and they mean different
/// things at different widths:
///
/// | | Open | Collapsed |
/// |---|---|---|
/// | Desktop | pinned at full width | per [`SidebarCollapse`]: full width, gone, or an icon rail |
/// | Tablet, phone | the drawer is over the screen | the drawer is away |
///
/// The icon rail is a desktop form only. Below 1024 the sidebar is a
/// drawer, and an open drawer is always the full sidebar with its
/// labels.
#[derive(Clone, Copy)]
pub struct SidebarState {
    /// Whether the drawer is open. Only means anything while the
    /// sidebar is a drawer.
    pub drawer: Signal<bool>,
    /// Whether the pinned sidebar is collapsed. Only means anything on
    /// a desktop, and only with a [`SidebarCollapse`] other than `Off`.
    /// Write it from a saved preference to restore the reader's choice.
    pub collapsed: Signal<bool>,
    collapse: SidebarCollapse,
}

impl SidebarState {
    /// A sidebar whose collapsed form on a desktop is `collapse`.
    pub fn new(collapse: SidebarCollapse) -> Self {
        Self { drawer: signal(false), collapsed: signal(false), collapse }
    }

    /// The sidebar's collapsed form.
    pub fn collapse(self) -> SidebarCollapse {
        self.collapse
    }

    /// The sidebar is a drawer at this width. TRACKED.
    pub fn is_drawer(self) -> bool {
        form_factor() != FormFactor::Desktop
    }

    /// The sidebar is drawn as a rail of icons right now. TRACKED. For
    /// the sidebar's own content that is not a [`SidebarItem`] (a logo
    /// that drops its wordmark, a footer that hides).
    pub fn is_rail(self) -> bool {
        self.collapse == SidebarCollapse::Icons && !self.is_drawer() && self.collapsed.get()
    }

    /// What a press on the [`SidebarToggle`] does: open the drawer where
    /// the sidebar is one, flip open and collapsed where it is pinned.
    pub fn toggle(self) {
        if runtime_core::untrack(|| self.is_drawer()) {
            self.drawer.set(true);
        } else if self.collapse != SidebarCollapse::Off {
            self.collapsed.set(!self.collapsed.peek());
        }
    }

    /// The width the sidebar takes right now. TRACKED.
    fn width(self, open: f32) -> f32 {
        if self.is_drawer() || !self.collapsed.get() {
            return open;
        }
        match self.collapse {
            SidebarCollapse::Off => open,
            SidebarCollapse::Hidden => 0.0,
            SidebarCollapse::Icons => SIDEBAR_RAIL_WIDTH,
        }
    }
}

impl Default for SidebarState {
    fn default() -> Self {
        Self::new(SidebarCollapse::Off)
    }
}

/// The width the sidebar pins from: the ladder's desktop.
const PIN_AT: Breakpoint = Breakpoint::Lg;

/// The raised content card's lift off the ground: a shadow's drop and
/// blur.
const RAISED_SHADOW_Y: f32 = 1.0;
const RAISED_SHADOW_BLUR: f32 = 3.0;

/// How the screen sits against the sidebar on a desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, IdealystSchema)]
pub enum FrameSurface {
    /// The sidebar and the screen are one surface, parted by a rule.
    #[default]
    Flat,
    /// The screen is a card on the app's ground, and the sidebar sits on
    /// that ground: a layer behind the content.
    Raised,
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct AppFrameProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// The sidebar's content: the app's destinations. Built once; the
    /// same nodes serve the pinned column and the drawer. They sit in the
    /// app's navigation landmark (`Role::Navigation`).
    pub sidebar: Vec<Element>,
    /// The sidebar's state: the same one its [`SidebarItem`]s and the
    /// headers' [`SidebarToggle`]s hold.
    #[prop(static)]
    pub state: SidebarState,
    /// How the screen sits against the sidebar. Normally the app's look,
    /// chosen once; a signal restyles the frame in place and remounts
    /// nothing.
    pub surface: FrameSurface,
    /// What the screen does as the drawer opens, on a tablet or a phone:
    /// stay put under it ([`DrawerMotion::Overlay`], the default) or slide
    /// aside with it ([`DrawerMotion::Push`]). A signal or `rx!` changes it
    /// in place.
    pub drawer_motion: DrawerMotion,
    /// The sidebar's width, open or as a drawer. A signal or `rx!` changes
    /// it in place. With `resize`, the pinned column takes that width
    /// instead and this is the drawer's alone.
    pub sidebar_width: f32,
    /// The pinned sidebar's edge becomes a handle the reader drags, as a
    /// [`SplitView`](crate::SplitView)'s rule does: drag it, its arrow keys
    /// once Tab reaches it, or a double press (back to
    /// [`reset_to`](SplitResize::reset_to)). The app owns the width signal
    /// and saves it from `on_end`. The width stays between `min` (200) and
    /// `max` ([`SIDEBAR_RESIZE_MAX`]) and leaves the screen at least
    /// `keep_other` (320). There is no handle where the sidebar is a drawer
    /// or collapsed, and a collapsed width never writes the signal. Static:
    /// a frame does not change layout.
    #[prop(static)]
    pub resize: Option<SplitResize>,
    /// The screen on show: a navigator's outlet, or a `Page`.
    pub children: Vec<Element>,
}

impl Default for AppFrameProps {
    fn default() -> Self {
        Self {
            test_id: None,
            sidebar: Vec::new(),
            state: SidebarState::default(),
            surface: Reactive::Static(FrameSurface::Flat),
            drawer_motion: Reactive::Static(DrawerMotion::Overlay),
            sidebar_width: Reactive::Static(SIDEBAR_WIDTH),
            resize: None,
            children: Vec::new(),
        }
    }
}

/// The app's frame (rule `app-frame`): the sidebar in its seats and the
/// screen beside it. On a desktop the sidebar is pinned, and collapses
/// as its [`SidebarState`] says (rule `sidebar`); on a tablet and a
/// phone it is a drawer over the screen, which then runs edge to edge.
/// `drawer_motion = DrawerMotion::Push` slides the screen aside with the
/// drawer instead of covering it.
///
/// `surface` is the one switch between the two looks. `Flat` parts the
/// sidebar from the screen with a rule. `Raised` puts the screen on a
/// card and the sidebar on the ground behind it. The card is drawn only
/// while the sidebar is pinned: with the sidebar away there is nothing
/// for the screen to be raised above, and a phone has no room to spend
/// on a margin.
///
/// The sidebar's colour covers its whole panel in both looks, under the
/// status bar and the home indicator too; only its content is inset from
/// them. Add no safe-area spacer to `sidebar`.
///
/// The rule between sidebar and screen is the panel's, so it runs the full
/// height too: the `Flat` look draws it pinned and as a drawer, `Raised`
/// only as a drawer, where there is no card to part them. A sidebar adds no
/// trailing border of its own.
///
/// The frame does not avoid the soft keyboard: the app viewport never
/// shrinks for it, and only a `keyboard_avoiding_view` moves out of its
/// way. On a phone, wrap the frame in one so a field near the bottom of a
/// screen stays above the keyboard:
/// `ui! { keyboard_avoiding_view { AppFrame(state = sidebar, ...) { ... } } }`.
///
/// # A sidebar the reader resizes
///
/// ```ignore
/// let width = signal(prefs.sidebar_width.unwrap_or(SIDEBAR_WIDTH));
/// AppFrame(
///     state = sidebar,
///     sidebar = items,
///     resize = Some(SplitResize::new(width).reset_to(SIDEBAR_WIDTH).on_end(save_width)),
/// ) {
///     { nav.outlet }
/// }
/// ```
///
/// A live width (`resize`, a signal `sidebar_width`, or a collapsing
/// sidebar) is laid out in Rust, so a server-rendered page paints its
/// first frame for the render's viewport until it hydrates.
///
/// ```ignore
/// let sidebar = SidebarState::new(SidebarCollapse::Icons);
/// AppFrame(
///     state = sidebar,
///     sidebar = vec![ui! {
///         SidebarItem(sidebar = sidebar, icon = Some(FOLDER), label = "Projects".to_string(), on_press = to_projects)
///         SidebarItem(sidebar = sidebar, icon = Some(USERS), label = "Workers".to_string(), on_press = to_workers)
///     }],
///     surface = FrameSurface::Raised,
/// ) {
///     { nav.outlet }
/// }
/// ```
#[component(children)]
pub fn AppFrame(props: AppFrameProps) -> Element {
    let AppFrameProps { test_id, sidebar, state, surface, drawer_motion, sidebar_width, resize, children } = props;
    // The `#[component(children)]` slot's flatten, not a staged list.
    let mut screen = Vec::with_capacity(children.len());
    for c in children {
        ChildList::append_to(c, &mut screen);
    }
    let mut destinations = Vec::with_capacity(sidebar.len());
    for c in sidebar {
        ChildList::append_to(c, &mut destinations);
    }
    let ground = {
        let surface = surface.clone();
        derived(move || match surface.get() {
            FrameSurface::Flat => FrameGroundSurface::Flat,
            FrameSurface::Raised => FrameGroundSurface::Raised,
        })
    };
    let side = {
        let surface = surface.clone();
        derived(move || match surface.get() {
            FrameSurface::Flat => FrameSidebarSurface::Flat,
            FrameSurface::Raised => FrameSidebarSurface::Raised,
        })
    };
    // The shell paints the panel edge to edge, safe areas included;
    // `FrameSidebar` fills only the inset seat inside them. Both take the
    // look's colour, or the drawer shows bands under the status bar and
    // over the home indicator.
    let panel_background = {
        let surface = surface.clone();
        Reactive::derive(move || match surface.get() {
            FrameSurface::Flat => SurfaceColor::Surface,
            FrameSurface::Raised => SurfaceColor::Background,
        })
    };
    // The rule between sidebar and screen. The shell draws it on the
    // edge-to-edge panel; a border on `FrameSidebar` would stop at the safe
    // areas. A pinned raised sidebar has none: the card's edge parts them.
    let panel_edge = {
        let surface = surface.clone();
        Reactive::derive(move || matches!(surface.get(), FrameSurface::Flat) || state.is_drawer())
    };
    // One sheet per look for the content rather than a variant: a
    // variant arm cannot be scoped to a breakpoint, and the card is the
    // desktop's alone. The seat picks between the two sheets, so a
    // change of look restyles the one node the screen is mounted in.
    let content_style = move || match surface.get() {
        FrameSurface::Flat => FrameContentFlat().into_style_application(),
        FrameSurface::Raised => FrameContentRaised().into_style_application(),
    };
    // The frame's own width, which a dragged sidebar leaves the screen
    // room in: measured from its layout, `0` until then.
    let split = signal(0.0_f32);
    let dragging = signal(false);
    let resize = resize.map(|r| r.default_max(SIDEBAR_RESIZE_MAX));
    // The sheets of a live width are built for one width the premint crawl
    // also builds, never the reader's saved one.
    let sheet_width = sidebar_width.static_value().unwrap_or(SIDEBAR_WIDTH);
    // A sidebar that collapses or is resized has a live width: the panel,
    // the screen's offset and the drawer's slide move together. One that
    // does neither keeps a STATIC width, which the shell bakes into its
    // sheets: a live width is laid out in Rust, so a server-rendered
    // page would paint its first frame for the dump's viewport.
    let width: Reactive<f32> = match (sidebar_width.live(), resize.clone()) {
        (LiveValue::Static(w), None) if state.collapse() == SidebarCollapse::Off => Reactive::Static(w),
        (open, None) => rx!(state.width(open.get())).into(),
        // The dragged width is the pinned column's; a drawer is not
        // resized, so a wide saved width never covers a phone.
        (open, Some(resize)) => {
            rx!(state.width(if state.is_drawer() { open.get() } else { drawn_width(&resize, split) })).into()
        }
    };
    // The handle, over the sidebar's edge. The frame measures itself only
    // for it.
    let measure = resize.is_some().then(|| measure_split(split));
    let on_frame_mount = move |h: &ViewHandle| {
        if let Some(measure) = measure {
            measure(h);
        }
    };
    let handle = resize.map(|resize| {
        let seat = HandleSeat {
            split,
            shown: Rc::new(move || !state.is_drawer() && (state.collapse() == SidebarCollapse::Off || !state.collapsed.get())),
            side_on_left: true,
            dragging,
            label: crate::layout_labels().resize_sidebar.clone(),
            test_id: "sidebar-resize",
        };
        ui! { ResizeHandle(resize = resize, seat = seat) }
    });
    ui! {
        view(style = FrameGround().surface(ground)) {
            AppShell(
                test_id = test_id,
                // The app's destinations are its navigation landmark, so a
                // screen reader can jump to them (web `role="navigation"`).
                sidebar = vec![ui! {
                    view(style = FrameSidebar().surface(side), a11y_role = Role::Navigation) { destinations }
                }],
                is_open = state.drawer,
                pin_at = PIN_AT,
                drawer_motion = drawer_motion,
                width = width,
                resizing = dragging,
                panel_background = panel_background,
                panel_edge = panel_edge,
                sheet_width = Some(sheet_width),
            ) {
                view(style = content_style) { screen }
            }
            if let Some(handle) = handle { handle }
        }.on_mount(on_frame_mount)
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct SidebarToggleProps {
    /// The [`AppFrame`]'s sidebar.
    #[prop(static)]
    pub sidebar: SidebarState,
    /// The ☰'s accessible name, where the sidebar is a drawer.
    #[prop(static)]
    pub label: String,
    /// The desktop control's name and tooltip while the sidebar is open.
    #[prop(static)]
    pub collapse_label: String,
    /// The desktop control's name and tooltip while it is collapsed.
    #[prop(static)]
    pub expand_label: String,
}

impl Default for SidebarToggleProps {
    fn default() -> Self {
        Self {
            sidebar: SidebarState::default(),
            label: crate::layout_labels().menu.clone(),
            collapse_label: crate::layout_labels().collapse_sidebar.clone(),
            expand_label: crate::layout_labels().expand_sidebar.clone(),
        }
    }
}

/// The control that works the [`AppFrame`]'s sidebar, for a
/// [`PageHeader`](crate::PageHeader)'s `leading` slot.
///
/// - Tablet, phone: ☰, which opens the drawer.
/// - Desktop: a panel glyph that collapses the sidebar and opens it
///   again, named and tooltipped for which of the two a press does. Not drawn where the sidebar does not collapse
///   ([`SidebarCollapse::Off`]): it is always there, and the control
///   would do nothing.
///
/// ```ignore
/// PageHeader(title = "Workers".to_string(), leading = Some(ui! { SidebarToggle(sidebar = sidebar) }))
/// ```
#[component]
pub fn SidebarToggle(props: &SidebarToggleProps) -> Element {
    let sidebar = props.sidebar;
    let (menu, collapse, expand) = (props.label.clone(), props.collapse_label.clone(), props.expand_label.clone());
    let press: Rc<dyn Fn()> = Rc::new(move || sidebar.toggle());
    let collapses = sidebar.collapse() != SidebarCollapse::Off;
    let form = move || match (sidebar.is_drawer(), collapses) {
        (true, _) => ToggleForm::Menu,
        (false, false) => ToggleForm::None,
        (false, true) if sidebar.collapsed.get() => ToggleForm::Expand,
        (false, true) => ToggleForm::Collapse,
    };
    // The forms hold different glyphs, or nothing, so they are a
    // `match`.
    ui! {
        match form() {
            ToggleForm::None => { view {} }
            ToggleForm::Menu => {
                IconButton(
                    icon = Some(MENU),
                    variant = variant::Ghost,
                    tone = tone::Neutral,
                    label = Some(menu.clone()),
                    on_click = press.clone(),
                    test_id = Some("sidebar-toggle"),
                )
            }
            ToggleForm::Collapse => {
                IconButton(
                    icon = Some(PANEL_LEFT_CLOSE),
                    variant = variant::Ghost,
                    tone = tone::Neutral,
                    label = Some(collapse.clone()),
                    tooltip = Some(collapse.clone()),
                    on_click = press.clone(),
                    test_id = Some("sidebar-toggle"),
                )
            }
            ToggleForm::Expand => {
                IconButton(
                    icon = Some(PANEL_LEFT_OPEN),
                    variant = variant::Ghost,
                    tone = tone::Neutral,
                    label = Some(expand.clone()),
                    tooltip = Some(expand.clone()),
                    on_click = press.clone(),
                    test_id = Some("sidebar-toggle"),
                )
            }
        }
    }
}

/// What a [`SidebarToggle`] is drawn as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToggleForm {
    /// Not drawn: a pinned sidebar that does not collapse.
    None,
    /// ☰: opens the drawer.
    Menu,
    /// Collapses the open sidebar.
    Collapse,
    /// Opens the collapsed sidebar.
    Expand,
}

/// How many of something wait at a [`SidebarItem`]'s destination, and how
/// loudly to say so: open tasks in `tone::Neutral`, expired
/// certifications in `tone::Danger`.
///
/// An open row draws it as a [`Tag`], soft and body-sized unless
/// [`variant`](Self::variant) and [`size`](Self::size) say otherwise: a
/// solid notification count is
/// `SidebarCount::new(waiting, tone::Info).variant(variant::Solid).size(TagSize::Sm)`.
/// The icon rail's dot takes only the tone.
#[derive(Clone)]
pub struct SidebarCount {
    value: LiveValue<i64>,
    tone: ToneRef,
    variant: TagVariant,
    size: TagSize,
}

impl SidebarCount {
    /// `value` of them, drawn in `tone`. A signal or `rx!` keeps it live.
    pub fn new(value: impl Into<LiveValue<i64>>, tone: impl Into<ToneRef>) -> Self {
        Self { value: value.into(), tone: tone.into(), variant: TagVariant::default(), size: TagSize::default() }
    }

    /// The row's tag draws in `variant` (`variant::Solid` for a filled
    /// count). Default Soft.
    pub fn variant(mut self, variant: impl Into<TagVariant>) -> Self {
        self.variant = variant.into();
        self
    }

    /// The row's tag draws at `size` (`TagSize::Sm` for a count's small
    /// round pill). Default Md.
    pub fn size(mut self, size: impl Into<TagSize>) -> Self {
        self.size = size.into();
        self
    }

    /// There is something to show. TRACKED.
    fn shows(&self) -> bool {
        self.value.get() > 0
    }
}

impl Default for SidebarCount {
    fn default() -> Self {
        Self::new(0, tone::Neutral)
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct SidebarItemProps {
    /// The [`AppFrame`]'s sidebar.
    #[prop(static)]
    pub sidebar: SidebarState,
    /// The destination's glyph: drawn before its label, and ALONE in
    /// the icon rail. Without one the rail draws the label's first
    /// letter.
    #[prop(static)]
    pub icon: Option<IconData>,
    /// The destination's name. In the icon rail it is the item's
    /// tooltip and accessible name.
    #[prop(static)]
    pub label: String,
    /// This is the destination on show: the row takes the active wash and
    /// tells assistive tech it is the current page (`CURRENT`, web
    /// `aria-current="page"`).
    pub active: bool,
    /// What waits there: the number at the row's end while the sidebar
    /// is open or a drawer, a dot on the glyph in the icon rail. Nothing
    /// is drawn at zero or below.
    #[prop(static)]
    pub count: Option<SidebarCount>,
    /// Go there. The drawer closes itself first.
    #[prop(static)]
    pub on_press: Rc<dyn Fn()>,
    /// The item's robot/E2E id.
    #[prop(static)]
    pub test_id: Option<&'static str>,
}

impl Default for SidebarItemProps {
    fn default() -> Self {
        Self {
            sidebar: SidebarState::default(),
            icon: None,
            label: String::new(),
            active: Reactive::Static(false),
            count: None,
            on_press: Rc::new(|| {}),
            test_id: None,
        }
    }
}

/// One destination in the sidebar (rule `sidebar`): its glyph and label
/// in a row. In the icon rail it is the SAME row, narrowed: the glyph
/// holds its size and place, the label fades as the sidebar closes over
/// it, and the label becomes the row's tooltip. A `count` follows it:
/// the number at the row's end, a dot on the glyph in the rail.
///
/// The row's side padding is the kit's ([`SIDEBAR_ITEM_PAD`]), set so
/// the glyph stands in the middle of the rail when the sidebar's content
/// is inset by [`SIDEBAR_INSET`] (idea-ui's `sm` step) on each side.
///
/// The row is idea-ui's pressable `ListItem` row, so on phones (the
/// drawer) it is at least `idea_ui::touch::MIN_TOUCH_TARGET_PX` tall, and
/// its natural height from `touch::touch_target_release()` up. An item
/// with no `icon` draws its label's first letter in the glyph's seat, in
/// the text color an icon would take.
///
/// Pressing it in a drawer closes the drawer before going.
///
/// ```ignore
/// SidebarItem(
///     sidebar = sidebar,
///     icon = Some(FOLDER),
///     label = "Projects".to_string(),
///     active = rx!(route.get() == "projects"),
///     on_press = to_projects,
/// )
/// ```
#[component]
pub fn SidebarItem(props: &SidebarItemProps) -> Element {
    let sidebar = props.sidebar;
    let glyph = props.icon;
    let label = props.label.clone();
    let active = props.active.clone();
    let count = props.count.clone();
    let test_id = props.test_id;
    let go = props.on_press.clone();
    // What stands in the glyph's seat for an item with no glyph of its
    // own, so every row's label starts on one line and the rail has
    // something to draw. Drawn in the glyph's ink (an `Icon` paints in the
    // theme's text color), not muted: muted text on the active row's
    // `surface_alt` wash measured 4.36:1, under WCAG AA's 4.5:1.
    let initial: String = label.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    // idea-ui's list row (so an app's restyle of it reaches the sidebar),
    // with the kit's side padding, clipped to the row's own box.
    let row_style = ListItemStyles::root()
        .set(active.clone().map(ListItemActive::from))
        .set(ListItemInteractive::from(true))
        .overridden(Some(&SlotOverride::from(StyleRules {
            padding_left: px(SIDEBAR_ITEM_PAD),
            padding_right: px(SIDEBAR_ITEM_PAD),
            overflow: Some(Overflow::Hidden),
            ..Default::default()
        })));
    let label_style = ListItemStyles::label()
        .overridden(Some(&SlotOverride::from(StyleRules { max_lines: Some(1), ..Default::default() })));
    let rest = move || match sidebar.is_rail() {
        false => ItemRestShown::On,
        true => ItemRestShown::Off,
    };
    let dot = count.clone();
    let seat = ui! {
        view(style = ItemGlyphSeat()) {
            if let Some(data) = glyph {
                Icon(data = data, size = ITEM_ICON_PX)
            } else {
                Typography(content = initial, kind = typography_kind::BodySm)
            }
            if let Some(count) = dot {
                RailDot(sidebar = sidebar, count = count)
            }
        }
    };
    let name = label.clone();
    let trail = ui! {
        view(style = ItemRest().shown(derived(rest))) {
            view(style = ItemLabel()) { text(style = label_style) { name } }
            if let Some(count) = count {
                RowCount(count = count)
            }
        }
    };
    let press = move || {
        sidebar.drawer.set(false);
        go();
    };
    // The active row is the open screen: `CURRENT` (web
    // `aria-current="page"`, selected natively), so assistive tech says
    // which destination is open as well as the wash shows it. A live
    // `active` writes it in place, keeping focus; a `Static(false)` row
    // carries no binding.
    let current = |on: bool| if on { AccessibilityTraits::CURRENT } else { AccessibilityTraits::empty() };
    let row = match active.live() {
        LiveValue::Static(on) => ui! {
            pressable(on_click = press, style = row_style, a11y_traits = current(on)) {
                seat
                trail
            }
        },
        live => ui! {
            pressable(on_click = press, style = row_style, a11y_state = move || current(live.get())) {
                seat
                trail
            }
        },
    };
    let row = idea_ui::testing::tag(row, test_id);
    ui! {
        // The rail has no label to read, so the row says its name on
        // hover; with the label on show it would only repeat it.
        Tooltip(text = label, side = ElementSide::End, disabled = rx!(!sidebar.is_rail())) {
            row
        }
    }
}

/// The count at an open row's end.
#[component]
fn RowCount(#[prop(static)] count: SidebarCount) -> Element {
    let value: Reactive<i64> = count.value.clone().into();
    let (tone, variant, size) = (count.tone.clone(), count.variant.clone(), count.size.clone());
    ui! {
        if count.shows() {
            Tag(label = number(value.clone()), tone = tone.clone(), variant = variant.clone(), size = size.clone())
        }
    }
}

/// `value` as a live label.
fn number(value: Reactive<i64>) -> Reactive<String> {
    rx!(value.get().to_string()).into()
}

/// The dot a count puts on the glyph while the sidebar is a rail, in the
/// count's tone. It fades in as the number beside the label fades out.
#[component]
fn RailDot(#[prop(static)] sidebar: SidebarState, #[prop(static)] count: SidebarCount) -> Element {
    // A token reference, so the dot follows a theme swap.
    let fill = with_idea_theme(|theme| count.tone.fill_bg(theme));
    let shown = move || match sidebar.is_rail() {
        true => RailDotStyleShown::On,
        false => RailDotStyleShown::Off,
    };
    let style = move || {
        RailDotStyle()
            .shown(shown())
            .into_style_application()
            .with_inline_merged(StyleRules { background: Some(fill.clone()), ..Default::default() })
    };
    ui! {
        if count.shows() {
            view(style = style.clone())
        }
    }
}

stylesheet! {
    // The glyph's own box, the glyph's size in both forms: what keeps it
    // in place as the row narrows, and the corner the rail's dot stands
    // on.
    ItemGlyphSeat<idea_ui::IdeaThemeRef> {
        base(_t) {
            position: Position::Relative,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            width: Length::Px(ITEM_ICON_PX),
            height: Length::Px(ITEM_ICON_PX),
            flex_shrink: 0.0,
        }
    }
}

stylesheet! {
    // The label and the count: the room the glyph leaves. It gives the
    // room up as the sidebar narrows and fades over the same slide.
    ItemRest<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: t.spacing.sm(),
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: Length::Px(0.0),
            min_width: Length::Px(0.0),
            overflow: Overflow::Hidden,
            opacity_transition: Transition::new(SIDEBAR_SLIDE_MS, Easing::EaseOut),
        }
        variant shown {
            #[default]
            on(_t) { opacity: 1.0 }
            off(_t) { opacity: 0.0 }
        }
    }
}

stylesheet! {
    // The label takes what the count leaves and is cut to one line, so a
    // narrowing row never wraps it into a taller one.
    ItemLabel<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: Length::Px(0.0),
            min_width: Length::Px(0.0),
        }
    }
}

stylesheet! {
    // On the glyph's top-right corner; presses pass through to the row.
    RailDotStyle<idea_ui::IdeaThemeRef> {
        base(t) {
            position: Position::Absolute,
            top: Length::Px(-RAIL_DOT_PX / 2.0),
            right: Length::Px(-RAIL_DOT_PX / 2.0),
            width: Length::Px(RAIL_DOT_PX),
            height: Length::Px(RAIL_DOT_PX),
            border_radius: t.radius.pill(),
            pointer_events: runtime_core::PointerEvents::None,
            opacity_transition: Transition::new(SIDEBAR_SLIDE_MS, Easing::EaseOut),
        }
        variant shown {
            #[default]
            off(_t) { opacity: 0.0 }
            on(_t) { opacity: 1.0 }
        }
    }
}

stylesheet! {
    // What shows wherever nothing else paints: round the raised card,
    // and behind the sidebar.
    FrameGround<idea_ui::IdeaThemeRef> {
        base(_t) {
            // What the resize handle is placed in.
            position: Position::Relative,
            flex_direction: FlexDirection::Column,
            width: Length::pct(100.0),
            height: Length::pct(100.0),
        }
        variant surface {
            #[default]
            flat(t) { background: t.color.surface() }
            raised(t) { background: t.color.background() }
        }
    }
}

stylesheet! {
    // Fills the shell's panel seat and paints over it, so the sidebar
    // takes the frame's look at both of its seats. Flat: the screen's
    // surface. Raised: the ground. The seat is inset from the safe areas,
    // so `panel_background` must name the same colour as each arm here, and
    // the rule beside it is the shell's `panel_edge`.
    FrameSidebar<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_height: Length::Px(0.0),
            // A collapsing sidebar clips what does not fit its width,
            // down to nothing where it is hidden.
            overflow: Overflow::Hidden,
        }
        variant surface {
            #[default]
            flat(t) { background: t.color.surface() }
            raised(t) { background: t.color.background() }
        }
    }
}

stylesheet! {
    // The screen's seat. A column with a floor of zero, so a bounded
    // page inside it is bounded by the window.
    FrameContentFlat<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            height: Length::pct(100.0),
            min_height: Length::Px(0.0),
            min_width: Length::Px(0.0),
        }
    }
}

stylesheet! {
    // The same seat, a card from `lg`: where the sidebar is pinned
    // beside it. No margin on the sidebar's side, so the card's edge
    // stands where the flat look's rule does. `overflow: hidden` clips
    // the page's square corners to the card's.
    FrameContentRaised<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            height: Length::pct(100.0),
            min_height: Length::Px(0.0),
            min_width: Length::Px(0.0),
        }
        breakpoint lg(t) {
            height: Length::Auto,
            flex_grow: 1.0,
            margin_top: t.spacing.sm(),
            margin_right: t.spacing.sm(),
            margin_bottom: t.spacing.sm(),
            border_radius: t.radius.lg(),
            border_width: 1.0,
            border_color: t.color.border(),
            background: t.color.surface(),
            overflow: Overflow::Hidden,
            shadow: Shadow { x: 0.0, y: RAISED_SHADOW_Y, blur: RAISED_SHADOW_BLUR, color: t.effect.shadow() },
        }
    }
}
