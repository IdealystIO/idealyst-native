//! Search: finding pages and sections, and the dialog it is typed into.

use std::rc::Rc;

use icons_lucide::{SEARCH, X};
use idea_theme::IdeaThemeRef;
use idea_ui::{variant, IconButton, Modal, ModalPresentation};
use idealyst::accessibility::{AccessibilityTraits, Role};
use idealyst::{
    component, component_styles, current_breakpoint, Color, derived, memo, navigate, on_defer, signal, styled_text, ui, AlignItems,
    Breakpoint, Element, FlexDirection, FontWeight, IntoElement, KeyEvent, KeyOutcome, Length, Ref, ScrollViewHandle, Signal, TextAlign,
    TextRun, TextRunStyle, ViewHandle,
};

use crate::theme::space;
use crate::context;
use crate::index::{Entry, Index};
use crate::theme::{mark, on_mark};
use crate::Kind;

/// The most results shown.
const MOST: usize = 20;

/// One result.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hit {
    pub title: String,
    /// The page's group, or `In Storage` for a section of it.
    pub place: String,
    pub address: String,
}

/// Pages whose title has `query`, then sections whose title has it, then pages
/// whose text has it. In a title, a match at its start comes first, then one at
/// the start of a word.
pub(crate) fn find(index: &Index, query: &str) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut titles: Vec<(u8, Hit)> = Vec::new();
    let mut sections: Vec<(u8, Hit)> = Vec::new();
    let mut texts: Vec<Hit> = Vec::new();
    for entry in &index.entries {
        let page = entry.page;
        let path = page.route.path();
        let hit = || Hit { title: page.title.into(), place: place(entry), address: path.into() };
        match rank(page.title, &query) {
            Some(r) => titles.push((r, hit())),
            None if contains(page.summary, &query) || contains(page.search, &query) => texts.push(hit()),
            None => {}
        }
        for (id, title) in page.headings {
            if let Some(r) = rank(title, &query) {
                let hit =
                    Hit { title: title.to_string(), place: format!("In {}", page.title), address: format!("{path}#{id}") };
                sections.push((r, hit));
            }
        }
    }
    // Stable, so equal matches stay in reading order.
    titles.sort_by_key(|(r, _)| *r);
    sections.sort_by_key(|(r, _)| *r);
    let ranked = titles.into_iter().chain(sections).map(|(_, hit)| hit);
    ranked.chain(texts).take(MOST).collect()
}

/// A page's group. A later page of an SDK also says which SDK.
fn place(entry: &Entry) -> String {
    if entry.kind == Kind::Sdk && !entry.first {
        format!("{}, {}", entry.group, entry.title)
    } else {
        entry.group.to_string()
    }
}

fn contains(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
}

fn rank(title: &str, query: &str) -> Option<u8> {
    let title = title.to_lowercase();
    let at = title.find(query)?;
    Some(match at {
        0 => 0,
        _ if !title[..at].ends_with(char::is_alphanumeric) => 1,
        _ => 2,
    })
}

/// `title` cut into runs, the ones that match `query` marked.
fn matched(title: &str, query: &str) -> Vec<(String, bool)> {
    let query = query.trim().to_lowercase();
    let lower = title.to_lowercase();
    // Lowercasing can change a letter's length ("İ"). Then the places found in
    // one text are not places in the other.
    if query.is_empty() || lower.len() != title.len() {
        return vec![(title.to_string(), false)];
    }
    let mut runs = Vec::new();
    let mut from = 0;
    for (at, found) in lower.match_indices(&query) {
        runs.push((title[from..at].to_string(), false));
        runs.push((title[at..at + found.len()].to_string(), true));
        from = at + found.len();
    }
    runs.push((title[from..].to_string(), false));
    runs.retain(|(text, _)| !text.is_empty());
    runs
}

/// A result as the list draws it: the query is part of it, because the matched
/// letters are.
#[derive(Clone, PartialEq)]
struct Row {
    at: usize,
    hit: Hit,
    query: String,
}

/// The results' scroller, for the chosen one to be kept in view.
#[derive(Clone, Copy)]
struct ResultsView {
    scroller: Ref<ScrollViewHandle>,
    window: Ref<ViewHandle>,
    y: Signal<f32>,
}

impl ResultsView {
    fn show(self, row: Ref<ViewHandle>) {
        let window = self.window.with(|h| h.absolute_frame()).flatten();
        let row = row.with(|h| h.absolute_frame()).flatten();
        let (Some(window), Some(row)) = (window, row) else { return };
        let above = row.y - window.y;
        let below = row.y + row.height - (window.y + window.height);
        let by = if above < 0.0 { above } else { below.max(0.0) };
        if by != 0.0 {
            self.scroller.with(|s| s.scroll_to(0.0, self.y.peek() + by));
        }
    }
}

/// The search dialog. Open while the site's `searching` is.
#[component]
pub(crate) fn Search() -> Element {
    let searching = context::site().searching;
    let close: Rc<dyn Fn()> = Rc::new(move || searching.set(false));
    let phone = memo(|| current_breakpoint().get() == Breakpoint::Xs);
    let presentation = memo(move || if phone.get() { ModalPresentation::FullScreen } else { ModalPresentation::Top });
    ui! {
        Modal(
            open = searching,
            presentation = presentation,
            top_offset = Some(72.0),
            width = 560.0,
            max_height = Some(480.0),
            scrolls = false,
            on_dismiss = Some(close),
            content = || ui! { SearchBody() },
        )
    }
}

/// The field and its results. Built each time the dialog opens, so it always
/// starts empty.
#[component]
fn SearchBody() -> Element {
    let site = context::site();
    let searching = site.searching;
    let index = site.index.clone();
    let query = signal(String::new());
    let chosen = signal(0usize);
    let hits = memo(move || find(&index, &query.get()));
    let rows = memo(move || {
        let query = query.get();
        let rows = hits.get().into_iter().enumerate();
        rows.map(|(at, hit)| Row { at, hit, query: query.clone() }).collect::<Vec<_>>()
    });
    let results = ResultsView { scroller: Ref::new(), window: Ref::new(), y: signal(0.0) };
    let phone = memo(|| current_breakpoint().get() == Breakpoint::Xs);

    let open = move |i: usize| {
        if let Some(hit) = hits.peek().get(i) {
            navigate(&hit.address);
            searching.set(false);
        }
    };
    let on_key = move |e: &KeyEvent| {
        let count = hits.peek().len();
        // Enter ends an input method's conversion before it means "open".
        if count == 0 || e.composing {
            return KeyOutcome::Default;
        }
        match e.key.as_str() {
            "ArrowDown" => chosen.set((chosen.peek() + 1) % count),
            "ArrowUp" => chosen.set((chosen.peek() + count - 1) % count),
            "Enter" => open(chosen.peek()),
            _ => return KeyOutcome::Default,
        }
        KeyOutcome::PreventDefault
    };
    let typed = move |text: String| {
        query.set(text);
        chosen.set(0);
    };
    ui! {
        view(style = SearchStyles::root()) {
            view(style = SearchStyles::bar()) {
                icon(data = SEARCH, size = 18.0, color = || idea_ui::tokens().color.text_muted().resolve())
                text_input(
                    style = SearchStyles::field(),
                    value = query,
                    on_change = typed,
                    on_key_down = on_key,
                    placeholder = "Search",
                    a11y_label = "Search the docs",
                    autofocus = true,
                )
                if phone.get() {
                    IconButton(
                        icon = Some(X),
                        variant = variant::Ghost,
                        tone = idea_ui::tone::Neutral,
                        label = Some("Close".to_string()),
                        on_click = move || searching.set(false),
                    )
                }
            }
            if query.get().trim().is_empty() {
                Nothing(title = "Search the docs", body = "Try a page name, a function or a word from the text.")
            } else if hits.get().is_empty() {
                Nothing(
                    title = idealyst::rx!(format!("No matches for “{}”", query.get().trim())),
                    body = "Check the spelling, or try a shorter word.",
                )
            } else {
                view(style = SearchStyles::results(), bind = results.window) {
                    scroll_view(
                        style = SearchStyles::scroller(),
                        bind = results.scroller,
                        on_scroll = move |_x, y| results.y.set(y),
                    ) {
                        view(style = SearchStyles::list(), a11y_role = Role::List) {
                            for row in rows, key = format!("{} {} {}", row.at, row.query, row.hit.address) {
                                Result(row = row.clone(), chosen = chosen, results = results, open = move || open(row.at))
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Nothing(title: String, body: String) -> Element {
    ui! {
        view(style = SearchStyles::nothing()) {
            text(style = SearchStyles::nothing_title()) { title }
            text(style = SearchStyles::nothing_body()) { body }
        }
    }
}

#[component]
fn Result(
    #[prop(static, required)] row: Row,
    #[prop(required)] chosen: Signal<usize>,
    #[prop(static, required)] results: ResultsView,
    #[prop(required)] open: idealyst::Handler,
) -> Element {
    let Row { at, hit, query } = row;
    let lit = memo(move || chosen.get() == at);
    // Called once for each part that lights.
    let state = move || derived(move || if lit.get() { SearchLit::On } else { SearchLit::Off });
    let runs: Vec<TextRun> = matched(&hit.title, &query)
        .into_iter()
        .map(|(text, hit)| {
            let bold = TextRunStyle { font_weight: hit.then_some(FontWeight::Bold), ..Default::default() };
            TextRun::styled(text, bold)
        })
        .collect();
    let title: Element = styled_text(runs).with_style(SearchStyles::title().lit(state())).into_element();
    let frame: Ref<ViewHandle> = Ref::new();
    on_defer(lit, move |now: &bool, _| {
        if *now {
            results.show(frame);
        }
    });
    let traits =
        move || if lit.get() { AccessibilityTraits::CURRENT } else { AccessibilityTraits::empty() };
    ui! {
        pressable(
            style = SearchStyles::result().lit(state()),
            on_click = open,
            on_hover = move |over| if over { chosen.set(at) },
            a11y_traits = traits,
        ) {
            view(style = SearchStyles::words(), bind = frame) {
                title
                text(style = SearchStyles::place().lit(state())) { hit.place }
            }
        }
    }
}

component_styles! {
    pub(crate) Search<IdeaThemeRef> {
        axis lit { #[default] off, on }
        slot root { base(_t) { flex_direction: FlexDirection::Column, min_height: 0.0, flex_shrink: 1.0 } }
        slot bar {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.sm(),
                min_height: 40.0,
                padding_bottom: t.spacing.md(),
                border_bottom_width: 1.0,
                border_bottom_color: t.color.border(),
            }
        }
        slot field {
            base(t) {
                flex_grow: 1.0,
                flex_basis: 0.0,
                min_width: 0.0,
                font_size: t.typography.body_xl_size(),
                color: t.color.text(),
                border_width: 0.0,
                background: Color("transparent".into()),
            }
        }
        slot results { base(_t) { flex_direction: FlexDirection::Column, min_height: 0.0, flex_shrink: 1.0 } }
        slot scroller { base(_t) { min_height: 0.0, flex_shrink: 1.0 } }
        slot list { base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.xs(), padding_top: t.spacing.sm() } }
        slot words {
            base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.xs(), padding_vertical: t.spacing.sm(), padding_horizontal: t.spacing.md() }
        }
        slot result {
            base(t) { width: Length::pct(100.0), border_radius: t.radius.sm() }
            variant lit { off(_t) {} on(_t) { background: mark() } }
        }
        slot title {
            base(t) { font_size: t.typography.body_size(), line_height: 20.0, color: t.color.text() }
            variant lit { off(_t) {} on(_t) { color: on_mark() } }
        }
        slot place {
            base(t) { font_size: t.typography.body_sm_size(), line_height: 18.0, color: t.color.text_muted() }
            variant lit { off(_t) {} on(_t) { color: on_mark() } }
        }
        slot nothing {
            base(t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                gap: t.spacing.xs(),
                padding_vertical: space::section(),
                padding_horizontal: t.spacing.lg(),
            }
        }
        slot nothing_title {
            base(t) { font_size: t.typography.body_size(), font_weight: FontWeight::Medium, text_align: TextAlign::Center, color: t.color.text() }
        }
        slot nothing_body { base(t) { font_size: t.typography.body_size(), text_align: TextAlign::Center, color: t.color.text_muted() } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DocsCrate, Page};
    use idealyst::Route;

    const fn page(
        path: &'static str,
        title: &'static str,
        search: &'static str,
        headings: &'static [(&'static str, &'static str)],
    ) -> Page {
        Page {
            route: Route::<()>::new(path, path),
            title,
            summary: "",
            headings,
            search,
            sources: &[],
            links: &[],
            api: &[],
            platforms: None,
            sdk: None,
            body: || idealyst::ui! { view {} },
        }
    }

    fn index() -> Index {
        static STORAGE: [Page; 1] = [page(
            "/sdk/storage",
            "Storage",
            "Values are strings. A signal can hold one.",
            &[("save", "Save a value"), ("limits", "Limits")],
        )];
        static CORE: [Page; 2] = [
            page("/core/signals", "Signals", "State that is read. Storage keeps it.", &[("read", "Read a signal")]),
            page("/core/effects", "Effects", "Work that follows a signal.", &[]),
        ];
        Index::new(vec![
            DocsCrate { title: "Storage", group: "Data", kind: Kind::Sdk, pages: &STORAGE },
            DocsCrate { title: "Reactivity", group: "Core", kind: Kind::Core, pages: &CORE },
        ])
    }

    fn addresses(query: &str) -> Vec<String> {
        find(&index(), query).into_iter().map(|h| h.address).collect()
    }

    /// T-8: by title, and by a word only the text has.
    #[test]
    fn finds_a_page_by_title_and_by_a_word_in_its_text() {
        assert_eq!(addresses("storage"), ["/sdk/storage", "/core/signals"]);
        assert_eq!(addresses("strings"), ["/sdk/storage"]);
        assert_eq!(addresses("bluetooth"), [""; 0]);
        assert_eq!(addresses("  "), [""; 0]);
    }

    #[test]
    fn titles_come_before_sections_and_sections_before_text() {
        assert_eq!(addresses("signal"), ["/core/signals", "/core/signals#read", "/core/effects", "/sdk/storage"]);
        assert_eq!(find(&index(), "save")[0].place, "In Storage");
    }

    #[test]
    fn the_matched_letters_are_cut_out() {
        let runs = |t, q| matched(t, q).into_iter().map(|(s, m)| if m { format!("[{s}]") } else { s }).collect::<String>();
        assert_eq!(runs("Read a signal", "SIG"), "Read a [sig]nal");
        assert_eq!(runs("İstanbul", "ist"), "İstanbul");
    }
}
