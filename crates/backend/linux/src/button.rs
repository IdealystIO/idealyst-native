//! `button`'s `leading_icon` / `trailing_icon` on `GtkButton`.
//!
//! Without icons the button keeps GTK's own label child. With them its child
//! is web's row: leading icon, label, trailing icon, centred, each icon 1em
//! of the button's font with a 0.4em gap (`css::BUTTON_CONTENT_STYLE`). The
//! icons paint in the button's CSS `color`, so they follow its style and its
//! disabled state as the label does.

use gtk4::prelude::*;

use runtime_shared::primitives::icon::IconData;

use crate::icon::IdealystIcon;

const ROW_CLASS: &str = "idealyst-button-row";
const ICON_CLASS: &str = "idealyst-button-icon";

/// Sizes and spacing in the button's own `em`. GTK CSS has no logical
/// margins, so the gap's side flips with the text direction.
const CSS: &str = "
.idealyst-button-icon { min-width: 1em; min-height: 1em; }
.idealyst-button-icon.leading { margin-right: 0.4em; }
.idealyst-button-icon.trailing { margin-left: 0.4em; }
.idealyst-button-icon.leading:dir(rtl) { margin-right: 0; margin-left: 0.4em; }
.idealyst-button-icon.trailing:dir(rtl) { margin-left: 0; margin-right: 0.4em; }
";

thread_local! {
    static CSS_INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn install_css(widget: &impl IsA<gtk4::Widget>) {
    if CSS_INSTALLED.with(|c| c.replace(true)) {
        return;
    }
    let provider = gtk4::CssProvider::new();
    provider.load_from_data(CSS);
    gtk4::style_context_add_provider_for_display(
        &widget.display(),
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// The icon row, when the button has one.
fn row(button: &gtk4::Button) -> Option<gtk4::Box> {
    button.child().and_downcast::<gtk4::Box>().filter(|b| b.has_css_class(ROW_CLASS))
}

fn row_label(row: &gtk4::Box) -> Option<gtk4::Label> {
    let mut child = row.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if let Ok(label) = widget.downcast::<gtk4::Label>() {
            return Some(label);
        }
    }
    None
}

fn row_icon(row: &gtk4::Box, side: &str) -> Option<IdealystIcon> {
    let mut child = row.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if widget.has_css_class(side) {
            return widget.downcast::<IdealystIcon>().ok();
        }
    }
    None
}

pub(crate) fn set_label(button: &gtk4::Button, text: &str) {
    match row(button).and_then(|row| row_label(&row)) {
        Some(label) => label.set_text(text),
        None => button.set_label(text),
    }
}

/// Set or swap the icons. An icon already there takes the new glyph in
/// place.
pub(crate) fn set_icons(
    button: &gtk4::Button,
    leading: Option<&IconData>,
    trailing: Option<&IconData>,
) {
    let text = match row(button).and_then(|row| row_label(&row)) {
        Some(label) => label.text().to_string(),
        None => button.label().map(|s| s.to_string()).unwrap_or_default(),
    };
    if leading.is_none() && trailing.is_none() {
        if row(button).is_some() {
            button.set_label(&text);
        }
        return;
    }
    install_css(button);
    let row = row(button).unwrap_or_else(|| {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        row.add_css_class(ROW_CLASS);
        row.set_halign(gtk4::Align::Center);
        row.set_valign(gtk4::Align::Center);
        row.append(&gtk4::Label::new(Some(&text)));
        button.set_child(Some(&row));
        // GTK drops `text-button`, and with it the theme's side padding,
        // once the child is not its own label. Keep the plain button's box.
        button.add_css_class("text-button");
        row
    });
    for (side, data) in [("leading", leading), ("trailing", trailing)] {
        match (row_icon(&row, side), data) {
            (Some(icon), Some(data)) => icon.set_data(data),
            (Some(icon), None) => row.remove(&icon),
            (None, Some(data)) => {
                let icon = IdealystIcon::new_following_css(data);
                icon.add_css_class(ICON_CLASS);
                icon.add_css_class(side);
                icon.set_valign(gtk4::Align::Center);
                if side == "leading" {
                    row.prepend(&icon);
                } else {
                    row.append(&icon);
                }
            }
            (None, None) => {}
        }
    }
}
