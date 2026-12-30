//! [`PageHeader`] — a screen's title row: where it is, the way back,
//! and the verbs that act on it.

use std::rc::Rc;

use icons_lucide::{ARROW_LEFT, CHEVRON_RIGHT, ELLIPSIS};
use idea_ui::{
    tone, typography_kind, variant, Button, Crumb, IconButton, IconButtonSize,
    IconButtonVariant, Spacer, Typography,
};
use runtime_core::Tokens as _;
use runtime_core::{
    accessibility::Role, component, derived, platform, pressable, stylesheet, ui, AlignItems, Cursor, Element,
    FlexDirection, IdealystSchema, IntoElement, Length, Platform, Reactive, StyleApplication,
};

use crate::overlay::{ActionMenu, VerbPress, VerbTrigger};
use crate::width::is_phone;
use crate::{layout_defaults, Action, OptionalSlot, PhonePrimary};
use crate::theme::follows_theme_step;
use crate::LayoutTheme;

/// The most verbs a header holds (rule `header-actions`): a fourth
/// means the screen has not decided what its primary act is.
pub const HEADER_MAX_ACTIONS: usize = 3;

/// The most verb glyphs a phone header's row holds, the primary's
/// counted, besides the ⋮: the [`glyph`](Action::glyph) verbs, then the
/// [`keep_on_phone`](Action::keep_on_phone) ones, then the primary. Two:
/// with a back arrow, two glyphs and the ⋮ a 390 px row still leaves the
/// title about half its width; a third would leave it a third. So a
/// header with a primary keeps one other glyph, and one without keeps
/// two.
pub const HEADER_MAX_PHONE_GLYPHS: usize = 2;

/// The most verbs a phone header keeps as glyphs beside a primary.
#[deprecated(note = "use HEADER_MAX_PHONE_GLYPHS, which counts the primary: a header without one keeps two")]
pub const HEADER_MAX_KEPT_ON_PHONE: usize = HEADER_MAX_PHONE_GLYPHS - 1;

/// The header row's least height, so a header with no action is as tall
/// as one with a button and the body does not shift between screens.
const HEADER_MIN_HEIGHT: f32 = 48.0;

/// The chevron between two crumbs, in px.
const CRUMB_CHEVRON_PX: f32 = 14.0;

/// Which form a [`HeaderWayBack`] takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, IdealystSchema)]
pub enum WayBack {
    /// The back arrow on iOS and Android at every width, and below 640
    /// on every other platform; [`Trail`](Self::Trail) from 640 up off
    /// iOS and Android. One press goes back wherever the window is a
    /// phone's, and a wider window names and links every level.
    #[default]
    Auto,
    /// The ancestors as a breadcrumb trail, each a link, and no arrow: a
    /// browser already has Back, and a trail names and links every level
    /// where an arrow is one anonymous step.
    Trail,
    /// A back arrow and no trail: on a phone a trail costs the title
    /// its room and its links are below touch size.
    Arrow,
}

impl WayBack {
    /// The form drawn on `platform` in a window that is (`phone`) or is
    /// not a phone's. An arrow needs somewhere to go back to: with no
    /// pop (`has_back` false) the trail is drawn instead, which a phone
    /// folds into "…".
    fn resolve(self, platform: Platform, phone: bool, has_back: bool) -> WayBack {
        let form = match self {
            WayBack::Auto => match platform {
                Platform::Ios | Platform::Android => WayBack::Arrow,
                _ if phone => WayBack::Arrow,
                _ => WayBack::Trail,
            },
            chosen => chosen,
        };
        match (form, has_back) {
            (WayBack::Arrow, false) => WayBack::Trail,
            (form, _) => form,
        }
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct PageHeaderProps {
    /// The page's name. It gives ground: anything sharing its row lets
    /// it truncate.
    pub title: String,
    /// SLOT, in place of the title's text: for an app that names the
    /// page some other way (the last crumb of its own trail, a title
    /// over a subtitle). It sits in the title's seat, which truncates
    /// before anything else in the row does, and on a phone with no
    /// verbs takes the rest of the row (stretch the content to run to
    /// its end).
    pub title_content: Option<Element>,
    /// SLOT, before everything: the app's way around (a
    /// [`SidebarToggle`](crate::SidebarToggle), a logo).
    pub leading: Option<Element>,
    /// SLOT, between `leading` and the title: the way back to where the
    /// screen came from. The app's choice: a [`HeaderWayBack`] for the
    /// kit's own, a [`HeaderTrail`] or a [`HeaderBackButton`] for one
    /// form at every platform, or anything of the app's.
    pub nav: Option<Element>,
    /// SLOT, after the title and the record's menu: the record's status
    /// (a chip, a progress bar). A phone does not draw it.
    #[prop(static)]
    pub status: OptionalSlot,
    /// SLOT, at the far end before the verbs: something that is not a
    /// verb (an avatar stack, a sync indicator). A phone does not draw
    /// it.
    #[prop(static)]
    pub trailing: OptionalSlot,
    /// The verbs that act on the page, at most [`HEADER_MAX_ACTIONS`],
    /// at most one of them [`primary`](Action::primary). Drawn as
    /// buttons, so a separator is skipped and a section's verbs stand in
    /// its place.
    #[prop(static)]
    pub actions: Vec<Action>,
    /// What applies to the whole record (Archive, Delete, "Save as
    /// template"): a ⋮ menu right after the title. Group it with
    /// [`Action::separator`] and [`Action::section`]; on a phone the
    /// groups follow the verbs folded into the same ⋮.
    #[prop(static)]
    pub menu: Vec<Action>,
    /// The form of the primary's glyph on a phone, for this header alone.
    /// `None` (the default) takes the app's
    /// [`LayoutDefaults::phone_primary`](crate::LayoutDefaults), which is
    /// [`PhonePrimary::Filled`] until the app installs another. From 640 up
    /// the primary is a labelled button either way.
    #[prop(static)]
    pub phone_primary: Option<PhonePrimary>,
}

impl Default for PageHeaderProps {
    fn default() -> Self {
        Self {
            title: Reactive::Static(String::new()),
            title_content: None,
            leading: None,
            nav: None,
            status: OptionalSlot::default(),
            trailing: OptionalSlot::default(),
            actions: Vec::new(),
            menu: Vec::new(),
            phone_primary: None,
        }
    }
}

/// A screen's title row (rules `header-slots`, `header-actions`,
/// `record-menu`). The header is slots in a fixed order; a screen fills
/// them and the header arranges them for the width.
///
/// ```text
/// wide   [leading] [nav] Title  ⋮ [status]   [trailing] ◧ [Search] [Export] [Add heading]
/// phone  [leading] [nav] Title                                           ◧  (+)  ⋮
/// ```
///
/// - What goes in a slot is the app's. The header decides only where
///   each slot stands, which ones a phone has room for, and that the
///   title gives ground first.
/// - The verbs are labelled buttons from 640 up, the primary last, with
///   any [`glyph`](Action::glyph) verb (a panel's toggle, showing it is
///   on with [`selected`](Action::selected)) as its glyph before them.
///   On a phone the primary is its glyph alone, filled or bare
///   ([`PhonePrimary`]: set for the app with
///   [`install_layout_defaults`](crate::install_layout_defaults), or for
///   one header with `phone_primary`), and every other verb
///   folds into ONE ⋮ with the record's menu — except the glyph verbs,
///   then the ones marked [`keep_on_phone`](Action::keep_on_phone) (and
///   given an icon), which stay as glyphs before the primary, the row
///   holding at most [`HEADER_MAX_PHONE_GLYPHS`] with the primary's. A
///   label is never shortened.
/// - The `status` and `trailing` slots are drawn from 640 up.
/// - The verbs (buttons, glyphs, ⋮) keep their size. When the row is too
///   narrow, the title truncates; nothing else gives.
/// - On a phone the row pads by `LayoutTheme`'s `header.phone_inset` and
///   spaces its seats by `header.phone_gap` (the phone gutter and 8 by
///   default), with `header.phone_pad_y` above and below (the theme's
///   `sm` step until set); from 640 by the gutter and `sm`.
///
/// The menus are [`ActionMenu`]s, so on a phone they open as action
/// sheets.
///
/// ```ignore
/// PageHeader(
///     title = rx!(project.get().name),
///     leading = Some(ui! { SidebarToggle(sidebar = sidebar) }),
///     nav = Some(ui! { HeaderWayBack(crumbs = vec![Crumb::linked("Projects", to_projects)], on_back = Some(pop)) }),
///     status = || ui! { Tag(label = "Active") },
///     actions = vec![
///         Action::new("Add heading", on_add).icon(PLUS).primary(),
///         Action::new("Export", on_export).icon(DOWNLOAD),
///     ],
///     menu = vec![Action::new("Archive", on_archive).icon(ARCHIVE)],
/// )
/// ```
#[component]
pub fn PageHeader(props: PageHeaderProps) -> Element {
    // The verbs are buttons: separators skipped, sections' verbs in their
    // place. The record's `menu` keeps its groups.
    let actions = Action::buttons(&props.actions);
    debug_assert!(
        actions.len() <= HEADER_MAX_ACTIONS,
        "rule `header-actions`: at most {HEADER_MAX_ACTIONS} actions",
    );
    debug_assert!(
        actions.iter().filter(|a| a.primary).count() <= 1,
        "rule `header-actions`: one filled primary at most",
    );
    let title = props.title;
    let leading = props.leading;
    let nav = props.nav;
    let title_content = props.title_content;
    let status = props.status;
    let trailing = props.trailing;
    let menu = props.menu;
    let phone_primary = props.phone_primary.unwrap_or_else(|| layout_defaults().phone_primary);
    let primary: Option<Action> = actions.iter().find(|a| a.primary).cloned();
    let others: Vec<Action> = actions.iter().filter(|a| !a.primary).cloned().collect();
    // On a phone: the verbs that stay as glyphs (the first ones asked for,
    // with an icon, up to the cap), then the phone's one menu — the verbs
    // that lost their button, then what the record's menu holds.
    let (kept, folded) = phone_split(&others, &menu, primary.is_some());
    // An empty menu is left out, not drawn empty: even with no trigger it
    // is a node in the row, which takes the row's gap (the primary then
    // stopped a gap short of the gutter, off the toolbar's edge).
    let folded_menu: Option<Vec<Action>> = (!folded.is_empty()).then_some(folded);
    let record_menu: Option<Vec<Action>> = (!menu.is_empty()).then(|| menu.clone());
    // Each form's verb seat, `None` when it would be empty (an empty seat
    // still takes the row's gap).
    let phone_verbs = (primary.is_some() || folded_menu.is_some() || !kept.is_empty())
        .then(|| (kept, primary.clone(), folded_menu));
    let wide_verbs = (primary.is_some() || !others.is_empty()).then(|| (others, primary));
    // On a phone with no verbs nothing follows the title, so there is no
    // Spacer (it would take the row's gap after the title) and the title's
    // seat takes the rest of the row, so a `title_content` can run to its
    // end.
    let phone_has_verbs = phone_verbs.is_some();
    let title_fill = derived(move || match is_phone() && !phone_has_verbs {
        true => HeaderTitleFill::On,
        false => HeaderTitleFill::Off,
    });
    ui! {
        view(style = HeaderRow().phone_pad(derived(|| {
            match follows_theme_step(LayoutTheme::tokens().header.phone_pad_y()) {
                true => HeaderRowPhonePad::Theme,
                false => HeaderRowPhonePad::Own,
            }
        }))) {
            if let Some(leading) = leading {
                leading
            }
            if let Some(nav) = nav {
                nav
            }
            view(style = HeaderTitle().fill(title_fill)) {
                if let Some(content) = title_content {
                    content
                } else {
                    Typography(
                        content = title,
                        kind = typography_kind::H3,
                        lines = Some(1_u32),
                        a11y_role = Some(Role::Header),
                        // The screen's title heads its outline, whatever
                        // size it is drawn at.
                        a11y_heading_level = Some(1_u8),
                    )
                }
            }
            // The two forms hold different elements, so they are a
            // `match`; it lives here so no screen writes one.
            // The verbs sit in a seat that never shrinks (`HeaderVerbs`):
            // the title is the one that gives.
            match is_phone() {
                true => {
                    if let Some((kept, primary, menu)) = phone_verbs.clone() {
                        Spacer()
                        PhoneVerbs(kept = kept, primary = primary, menu = menu, primary_form = phone_primary)
                    }
                }
                false => {
                    if let Some(actions) = record_menu.clone() {
                        view(style = HeaderVerbs()) {
                            ActionMenu(actions = actions, size = IconButtonSize::Md)
                        }
                    }
                    if let Some(build) = status.0.clone() {
                        { build() }
                    }
                    Spacer()
                    if let Some(build) = trailing.0.clone() {
                        { build() }
                    }
                    if let Some((others, primary)) = wide_verbs.clone() {
                        WideVerbs(others = others, primary = primary)
                    }
                }
            }
        }
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct HeaderWayBackProps {
    /// The page's ancestors, root first, each normally
    /// [`Crumb::linked`]. Drawn where the form is a trail.
    #[prop(static)]
    pub crumbs: Vec<Crumb>,
    /// Pop one level. Drawn as an arrow where the form is one.
    #[prop(static)]
    pub on_back: Option<Rc<dyn Fn()>>,
    /// Which form to take. Leave it `Auto`.
    #[prop(static)]
    pub form: WayBack,
}

impl Default for HeaderWayBackProps {
    fn default() -> Self {
        Self { crumbs: Vec::new(), on_back: None, form: WayBack::Auto }
    }
}

/// The kit's own way back, for a [`PageHeader`]'s `nav` slot (rule
/// `header-nav`): a screen hands it both the ancestors and a pop, and it
/// draws the form [`WayBack::Auto`] picks: a [`HeaderBackButton`] on iOS
/// and Android and in a phone-width window anywhere, a [`HeaderTrail`]
/// from 640 up on the web and the desktop. Crossing 640 swaps the two.
///
/// An app that wants one form everywhere, or its own, fills the slot
/// with that instead.
///
/// ```ignore
/// HeaderWayBack(crumbs = vec![Crumb::linked("Projects", to_projects)], on_back = Some(pop))
/// ```
#[component]
pub fn HeaderWayBack(props: &HeaderWayBackProps) -> Element {
    let form = props.form;
    let crumbs = props.crumbs.clone();
    let has_back = props.on_back.is_some();
    let back = props.on_back.clone().unwrap_or_else(|| Rc::new(|| {}));
    // The platform cannot change under a mounted screen; the width can,
    // so the form is a branch on it.
    let on = platform();
    ui! {
        match form.resolve(on, is_phone(), has_back) == WayBack::Arrow {
            true => {
                HeaderBackButton(on_back = back.clone())
            }
            false => {
                HeaderTrail(crumbs = crumbs.clone())
            }
        }
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct HeaderBackButtonProps {
    /// Pop one level.
    #[prop(static)]
    pub on_back: Rc<dyn Fn()>,
}

impl Default for HeaderBackButtonProps {
    fn default() -> Self {
        Self { on_back: Rc::new(|| {}) }
    }
}

/// A back arrow, for a [`PageHeader`]'s `nav` slot.
///
/// ```ignore
/// HeaderBackButton(on_back = pop)
/// ```
#[component]
pub fn HeaderBackButton(props: &HeaderBackButtonProps) -> Element {
    ui! {
        IconButton(
            icon = Some(ARROW_LEFT),
            variant = variant::Ghost,
            tone = tone::Neutral,
            size = IconButtonSize::Md,
            label = Some(crate::layout_labels().back.clone()),
            on_click = props.on_back.clone(),
            test_id = Some("header-back"),
        )
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct HeaderTrailProps {
    /// The page's ancestors, root first. Empty draws nothing.
    #[prop(static)]
    pub crumbs: Vec<Crumb>,
    /// On a phone, fold the ancestors into one "…" menu so the row
    /// stays one line. Off: every ancestor is drawn at every width, and
    /// keeping the row to one line is the app's.
    #[prop(static)]
    pub fold_on_phone: bool,
}

impl Default for HeaderTrailProps {
    fn default() -> Self {
        Self { crumbs: Vec::new(), fold_on_phone: true }
    }
}

/// A breadcrumb trail of the page's ancestors, for a [`PageHeader`]'s
/// `nav` slot. Each ancestor in a row with a chevron after it; the page
/// itself is the header's title, after the last chevron.
///
/// With `fold_on_phone` (the default), a phone draws ONE "…" that lists
/// the ancestors, nearest last, as an action sheet. That is one answer
/// to a trail that does not fit; an app with another passes its own
/// element to the slot.
///
/// ```ignore
/// HeaderTrail(crumbs = vec![Crumb::linked("Projects", to_projects)])
/// ```
#[component]
pub fn HeaderTrail(props: &HeaderTrailProps) -> Element {
    let crumbs = props.crumbs.clone();
    let has_crumbs = !crumbs.is_empty();
    let fold = props.fold_on_phone;
    let hidden: Vec<Action> = crumbs
        .iter()
        .map(|c| Action::new(c.label.get(), c.on_press.clone().unwrap_or_else(|| Rc::new(|| {}))))
        .collect();
    ui! {
        if has_crumbs {
            match fold && is_phone() {
                true => {
                    ActionMenu(
                        actions = hidden.clone(),
                        icon = Some(ELLIPSIS),
                        label = crate::layout_labels().show_pages_above.clone(),
                        size = IconButtonSize::Md,
                        test_id = Some("header-crumbs-more"),
                    )
                    CrumbChevron()
                }
                false => {
                    for c in crumbs.iter().enumerate(), key = c.0 {
                        HeaderCrumb(crumb = c.1.clone())
                        CrumbChevron()
                    }
                }
            }
        }
    }
}

/// The chevron after an ancestor.
///
/// ```ignore
/// CrumbChevron()
/// ```
#[component]
fn CrumbChevron() -> Element {
    // The `icon` primitive rather than `Icon`: the colour is a token
    // closure, which is the primitive's own spelling.
    ui! {
        icon(
            data = CHEVRON_RIGHT,
            size = CRUMB_CHEVRON_PX,
            color = || idea_ui::tokens().color.text_muted().resolve(),
        )
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
struct HeaderCrumbProps {
    /// The ancestor.
    #[prop(static)]
    pub crumb: Crumb,
}

impl Default for HeaderCrumbProps {
    fn default() -> Self {
        Self { crumb: Crumb::new(String::new()) }
    }
}

/// One ancestor: a link where it has somewhere to go, muted text where
/// it does not.
///
/// ```ignore
/// HeaderCrumb(crumb = Crumb::linked("Projects", to_projects))
/// ```
#[component]
fn HeaderCrumb(props: &HeaderCrumbProps) -> Element {
    let label = props.crumb.label.clone();
    let text = ui! { Typography(content = label, muted = true) };
    match props.crumb.on_press.clone() {
        // `pressable` takes its children by value: `ui!` owns no
        // pressable tag, so the vec is the primitive's signature.
        // idealyst-lint-disable-next-line prefer-ui-macro -- `ui!` has no pressable tag
        Some(go) => pressable(vec![text], move || go())
            .with_style(StyleApplication::new(CrumbLink::sheet()))
            .into_element(),
        None => text,
    }
}

#[runtime_core::props]
#[derive(IdealystSchema, Default)]
struct PhoneVerbsProps {
    /// The verbs kept as glyphs, before the primary.
    #[prop(static)]
    pub kept: Vec<Action>,
    /// The screen's primary verb.
    #[prop(static)]
    pub primary: Option<Action>,
    /// The ⋮'s entries; `None` draws no ⋮.
    #[prop(static)]
    pub menu: Option<Vec<Action>>,
    /// The form of the primary's glyph.
    #[prop(static)]
    pub primary_form: PhonePrimary,
}

/// A phone header's verbs: the kept glyphs, the primary's glyph, the ⋮,
/// in one seat that never shrinks.
///
/// ```ignore
/// PhoneVerbs(kept = kept, primary = Some(add), menu = Some(folded))
/// ```
#[component]
fn PhoneVerbs(props: &PhoneVerbsProps) -> Element {
    let form = props.primary_form;
    let (kept, primary, menu) = (props.kept.clone(), props.primary.clone(), props.menu.clone());
    ui! {
        view(style = HeaderVerbs()) {
            for a in kept.iter(), key = a.label.clone() {
                HeaderKept(action = a.clone())
            }
            if let Some(a) = primary.clone() {
                HeaderPrimary(action = a, compact = true, form = form)
            }
            if let Some(actions) = menu.clone() {
                ActionMenu(actions = actions, size = IconButtonSize::Md)
            }
        }
    }
}

#[runtime_core::props]
#[derive(IdealystSchema, Default)]
struct WideVerbsProps {
    /// The labelled verbs before the primary.
    #[prop(static)]
    pub others: Vec<Action>,
    /// The screen's primary verb, last.
    #[prop(static)]
    pub primary: Option<Action>,
}

/// A wide header's verbs: the glyph verbs as glyphs, then labelled
/// buttons, the primary last, in one seat that never shrinks.
///
/// ```ignore
/// WideVerbs(others = others, primary = Some(add))
/// ```
#[component]
fn WideVerbs(props: &WideVerbsProps) -> Element {
    let primary = props.primary.clone();
    let (glyphs, labelled): (Vec<Action>, Vec<Action>) =
        props.others.iter().cloned().partition(|a| a.glyph && a.icon.is_some());
    ui! {
        view(style = HeaderVerbs()) {
            for a in glyphs.iter(), key = a.label.clone() {
                VerbTrigger(action = a.clone(), trigger = glyph_verb(a.clone()))
            }
            for a in labelled.iter(), key = a.label.clone() {
                VerbTrigger(action = a.clone(), trigger = outlined_verb(a.clone()))
            }
            if let Some(a) = primary.clone() {
                HeaderPrimary(action = a, compact = false)
            }
        }
    }
}

/// A phone header's verbs that keep a glyph button, and the ⋮'s entries.
/// Kept: the [`glyph`](Action::glyph) verbs, then the
/// [`keep_on_phone`](Action::keep_on_phone) ones, each with an icon, as
/// far as [`HEADER_MAX_PHONE_GLYPHS`] allows beside the primary's
/// (`has_primary`), in that order. Folded: every other verb in order,
/// then the record's menu.
fn phone_split(others: &[Action], menu: &[Action], has_primary: bool) -> (Vec<Action>, Vec<Action>) {
    let room = HEADER_MAX_PHONE_GLYPHS - usize::from(has_primary);
    let glyph = |a: &Action| a.icon.is_some() && a.glyph;
    let kept_asked = |a: &Action| a.icon.is_some() && a.keep_on_phone && !a.glyph;
    let order = (0..others.len()).filter(|&i| glyph(&others[i])).chain((0..others.len()).filter(|&i| kept_asked(&others[i])));
    let kept_at: Vec<usize> = order.take(room).collect();
    let kept = kept_at.iter().map(|&i| others[i].clone()).collect();
    // The rest fold in the order the screen gave them, then the record's menu.
    let mut folded: Vec<Action> =
        others.iter().enumerate().filter(|(i, _)| !kept_at.contains(i)).map(|(_, a)| a.clone()).collect();
    folded.extend(menu.iter().cloned());
    (kept, folded)
}

#[runtime_core::props]
#[derive(IdealystSchema, Default)]
struct HeaderKeptProps {
    /// The verb kept on a phone.
    #[prop(static)]
    pub action: Action,
}

/// A verb a phone header keeps in its row: its glyph alone, unfilled, as
/// the ⋮ beside it is, named by its label.
///
/// ```ignore
/// HeaderKept(action = search)
/// ```
#[component]
fn HeaderKept(props: &HeaderKeptProps) -> Element {
    let a = props.action.clone();
    let trigger = glyph_verb(a.clone());
    ui! { VerbTrigger(action = a, trigger = trigger) }
}

/// A verb as its glyph alone — a header's [`glyph`](Action::glyph) and
/// kept verbs, an action bar's glyph verbs — unfilled, named by its
/// label, in the icon button's selected fill while the verb is
/// [`selected`](Action::selected), pressing as [`VerbTrigger`] says.
pub(crate) fn glyph_verb(a: Action) -> Rc<dyn Fn(VerbPress) -> Element> {
    Rc::new(move |p: VerbPress| {
        let a = a.clone();
        ui! {
            IconButton(
                icon = a.icon,
                on_click = p.on_click.clone(),
                activation = p.activation,
                bind_to = p.bind_to,
                tone = a.tone.clone().unwrap_or_else(|| tone::Neutral.into()),
                variant = variant::Ghost,
                size = IconButtonSize::Md,
                selected = a.selected_now(),
                disabled = a.disabled_now(),
                label = Some(a.label.clone()),
                test_id = a.test_id,
            )
        }
    })
}

/// A labelled, outlined verb button — a wide header's other verbs — pressing
/// as [`VerbTrigger`] says.
fn outlined_verb(a: Action) -> Rc<dyn Fn(VerbPress) -> Element> {
    Rc::new(move |p: VerbPress| {
        let a = a.clone();
        ui! {
            Button(
                label = a.label.clone(),
                on_click = p.on_click.clone(),
                activation = p.activation,
                bind_to = p.bind_to,
                tone = a.tone.clone().unwrap_or_else(|| tone::Neutral.into()),
                variant = variant::Outlined,
                loading = a.busy_now(),
                disabled = a.disabled_now(),
                leading_icon = a.icon,
                test_id = a.test_id,
            )
        }
    })
}

#[runtime_core::props]
#[derive(IdealystSchema, Default)]
struct HeaderPrimaryProps {
    /// The screen's primary verb.
    #[prop(static)]
    pub action: Action,
    /// The phone form: the glyph alone, when the verb has one.
    #[prop(static)]
    pub compact: bool,
    /// How the phone form's glyph is drawn; unused by a labelled button.
    #[prop(static)]
    pub form: PhonePrimary,
}

/// The header's primary verb: a filled, labelled button, or on a phone its
/// glyph alone, filled or bare as `form` says. A verb with no glyph keeps
/// its label there, whole.
///
/// ```ignore
/// HeaderPrimary(action = add, compact = true)
/// ```
#[component]
fn HeaderPrimary(props: &HeaderPrimaryProps) -> Element {
    let a = props.action.clone();
    let compact = props.compact;
    let verb = a.clone();
    let glyph_look: IconButtonVariant = match props.form {
        PhonePrimary::Filled => variant::Filled.into(),
        PhonePrimary::Bare => variant::Ghost.into(),
    };
    let trigger: Rc<dyn Fn(VerbPress) -> Element> = Rc::new(move |p: VerbPress| {
        let a = verb.clone();
        let tone = a.tone.clone().unwrap_or_else(|| tone::Primary.into());
        match (compact, a.icon) {
            (true, Some(glyph)) => ui! {
                IconButton(
                    icon = Some(glyph),
                    on_click = p.on_click.clone(),
                    activation = p.activation,
                    bind_to = p.bind_to,
                    tone = tone,
                    variant = glyph_look.clone(),
                    size = IconButtonSize::Md,
                    disabled = a.disabled_now(),
                    label = Some(a.label.clone()),
                    test_id = a.test_id,
                )
            },
            _ => ui! {
                Button(
                    label = a.label.clone(),
                    on_click = p.on_click.clone(),
                    activation = p.activation,
                    bind_to = p.bind_to,
                    tone = tone,
                    loading = a.busy_now(),
                    disabled = a.disabled_now(),
                    leading_icon = a.icon,
                    test_id = a.test_id,
                )
            },
        }
    });
    ui! { VerbTrigger(action = a, trigger = trigger) }
}

stylesheet! {
    // A link with no box of its own, so the first crumb's text stands
    // on the gutter's edge, where the body's does.
    CrumbLink<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_shrink: 0.0,
            cursor: Cursor::Pointer,
        }
        state hovered(_t) { opacity: 0.7 }
        state pressed(_t) { opacity: 0.5 }
        transitions { opacity: 120ms EaseOut }
    }
}

stylesheet! {
    // In the page gutter, so the title's left edge is the body's. On a
    // phone the side padding, the gap and the top and bottom padding are
    // the header's own tokens (`layout-header-phone-inset`, `-gap`,
    // `-pad-y`; by default the phone gutter, 8 and the theme's `sm`), so
    // an app can stand ghost glyphs on the body's edge and close up the
    // rows.
    HeaderRow<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: LayoutTheme::tokens().header.phone_gap(),
            min_height: Length::Px(HEADER_MIN_HEIGHT),
            padding_left: LayoutTheme::tokens().header.phone_inset(),
            padding_right: LayoutTheme::tokens().header.phone_inset(),
            padding_top: LayoutTheme::tokens().header.phone_pad_y(),
            padding_bottom: LayoutTheme::tokens().header.phone_pad_y(),
        }
        breakpoint sm(t) {
            gap: t.spacing.sm(),
            padding_top: t.spacing.sm(),
            padding_bottom: t.spacing.sm(),
            padding_left: LayoutTheme::tokens().gutter.tablet(),
            padding_right: LayoutTheme::tokens().gutter.tablet(),
        }
        breakpoint lg(t) {
            padding_left: LayoutTheme::tokens().gutter.desktop(),
            padding_right: LayoutTheme::tokens().gutter.desktop(),
        }
        // `theme` while `header.phone_pad_y` is unset. Variant arms sort
        // after the breakpoint arms, and `sm` is what every width takes
        // then, so it needs no breakpoint of its own.
        variant phone_pad {
            #[default]
            theme(t) {
                padding_top: t.spacing.sm(),
                padding_bottom: t.spacing.sm(),
            }
            own(_t) {}
        }
    }
}

stylesheet! {
    // The header's verbs, side by side at the row's gap, at their own
    // size: a row too narrow for the title and the buttons truncates the
    // title instead of squeezing a button (a phone's glyph button shrank
    // to 26 of its 34 px beside a long crumb).
    HeaderVerbs<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: LayoutTheme::tokens().header.phone_gap(),
            flex_shrink: 0.0,
        }
        breakpoint sm(t) {
            gap: t.spacing.sm(),
        }
    }
}

stylesheet! {
    // Shrinks before anything else in the row does, and never grows
    // while something follows it: the record's menu follows the title,
    // not the row's far end. `fill` (a phone row with no verbs) lets it
    // take the rest of the row.
    HeaderTitle<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 1.0,
            min_width: Length::Px(0.0),
        }
        variant fill {
            #[default]
            off(_t) {}
            on(_t) { flex_grow: 1.0 }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_is_a_back_arrow_on_ios_and_android_at_every_width() {
        for phone in [true, false] {
            assert_eq!(WayBack::Auto.resolve(Platform::Ios, phone, true), WayBack::Arrow);
            assert_eq!(WayBack::Auto.resolve(Platform::Android, phone, true), WayBack::Arrow);
        }
    }

    /// ade #980: on a phone-width browser `Auto` drew the trail folded
    /// into "…", so going back took two presses (open the sheet, pick the
    /// crumb). Off iOS and Android a phone width draws the arrow; 640 up
    /// keeps the trail.
    #[test]
    fn regression_980_auto_is_a_back_arrow_at_phone_width_off_ios_and_android() {
        for platform in [Platform::Web, Platform::MacOs] {
            assert_eq!(WayBack::Auto.resolve(platform, true, true), WayBack::Arrow, "{platform:?}");
            assert_eq!(WayBack::Auto.resolve(platform, false, true), WayBack::Trail, "{platform:?}");
        }
    }

    #[test]
    fn a_chosen_form_holds_on_every_platform_and_width() {
        for phone in [true, false] {
            assert_eq!(WayBack::Arrow.resolve(Platform::Web, phone, true), WayBack::Arrow);
            assert_eq!(WayBack::Trail.resolve(Platform::Ios, phone, true), WayBack::Trail);
        }
    }

    /// An arrow with nowhere to go drew an empty view; with no pop the
    /// trail stands in.
    #[test]
    fn regression_an_arrow_with_no_pop_draws_the_trail() {
        assert_eq!(WayBack::Arrow.resolve(Platform::Web, true, false), WayBack::Trail);
        assert_eq!(WayBack::Auto.resolve(Platform::Ios, false, false), WayBack::Trail);
        assert_eq!(WayBack::Auto.resolve(Platform::Web, true, false), WayBack::Trail);
    }
}
