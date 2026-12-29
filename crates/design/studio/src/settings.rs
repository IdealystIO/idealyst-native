//! The settings pane (spec 3868 UI-1): a head that names the definition,
//! with **Copy for your agent**, over the **Props** and **Theme** tabs.
//! Props holds the open component's props and events (`design3`); the event
//! log is fixed at the pane's foot, under both tabs.

use std::rc::Rc;

use idea_ui::{
    ControlSize, SegmentOption, SegmentedControl, Stack, StackAlign, StackAxis, StackGap, StackJustify, StackPadding, Typography,
    TypographyKind, MONO_FONT_STACK,
};
use runtime_core::{component, rx, stylesheet, ui, Element, FlexDirection, FontFamily, Length};

use crate::copy::CopyForAgent;
use crate::design3::{EventLog, HarnessPanel};
use crate::shell::Studio;
use crate::theme_page::ThemeTab;

/// The tabs' ids.
pub(crate) const PROPS_TAB: &str = "props";
pub(crate) const THEME_TAB: &str = "theme";

#[component]
pub(crate) fn SettingsPane(#[prop(required, static)] s: Studio) -> Element {
    let labels = s.labels.get();
    // One copy for each place the harness draws.
    let (harness_words, log_words) = (labels.props.clone(), labels.props.clone());
    let options = vec![
        SegmentOption::new(PROPS_TAB, labels.props_tab.clone()),
        SegmentOption::new(THEME_TAB, labels.theme_tab.clone()),
    ];
    let pick: Rc<dyn Fn(String)> = Rc::new(move |id: String| s.tab.set(id));
    let name = rx!(s.d3.design.get().map(|d| d.name).filter(|n| !n.is_empty()).unwrap_or_else(|| s.open_name()));
    let doc = rx!(s.d3.design.get().map(|d| d.doc).unwrap_or_default());
    let path = rx!(s.current.get());
    let copied: Rc<dyn Fn() -> String> = Rc::new(move || s.head_reference());
    ui! {
        view(style = PaneColumn(), test_id = "studio-settings") {
            Stack(gap = StackGap::Xs, padding = StackPadding::Sm) {
                Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, justify = StackJustify::Between, wrap = true) {
                    Typography(content = name, kind = TypographyKind::BodyLg, weight = Some(runtime_core::FontWeight::SemiBold))
                    CopyForAgent(text = copied, labels = labels.clone(), test_id = Some("studio-copy"))
                }
                if !s.d3.design.get().map(|d| d.doc).unwrap_or_default().is_empty() {
                    Typography(content = doc.clone(), kind = TypographyKind::Caption, muted = true)
                }
                Typography(content = path, kind = TypographyKind::Overline, muted = true, font = Some(FontFamily::System(MONO_FONT_STACK.into())))
                SegmentedControl(value = rx!(s.tab.get()), on_change = pick, options = options, size = ControlSize::Sm, block = true)
            }
            scroll_view(style = PaneScroll()) {
                Stack(padding = StackPadding::Sm) {
                    if s.tab.get() == THEME_TAB {
                        ThemeTab(s = s)
                    } else {
                        HarnessPanel(s = s, labels = harness_words.clone())
                    }
                }
            }
            if s.d3.logs() {
                view(style = PaneFoot()) {
                    EventLog(f = s.d3, labels = log_words.clone())
                }
            }
        }.a11y_label(s.labels.get().settings)
    }
}

stylesheet! {
    PaneColumn<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_height: Length::Px(0.0),
            min_width: Length::Px(0.0),
            background: t.color.surface(),
        }
    }
}

stylesheet! {
    PaneFoot<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_shrink: 0.0,
            padding_horizontal: t.spacing.sm(),
            padding_bottom: t.spacing.sm(),
        }
    }
}

stylesheet! {
    PaneScroll<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: Length::Px(0.0),
            min_height: Length::Px(0.0),
        }
    }
}
