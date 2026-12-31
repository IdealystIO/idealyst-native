//! The parts of an SDK's first page that come from the SDK itself: how to add
//! it, where it works, and its public items.

use codeblock::{code_block, rust};
use idea_theme::IdeaThemeRef;
use idealyst::accessibility::Role;
use idealyst::{component, component_styles, signal, ui, Element, FlexDirection, FontWeight, Overflow};

use crate::context;
use crate::example::{ExampleStyles, SourceBox};
use crate::prose::{Markup, ProseSize};
use crate::theme::{mono, palette, scheme};
use crate::ApiItem;

/// The `Cargo.toml` line for the documented crate, at its current version.
/// `register` is the line an app adds to `register_scene_extensions`, for an
/// SDK that draws something of its own.
#[component]
pub fn Install(#[prop(static)] register: Option<String>) -> Element {
    let sdk = context::page().and_then(|p| p.entry.page.sdk);
    let line = sdk.map(|sdk| {
        format!(
            "[dependencies]\n{} = {{ version = \"{}\", registry = \"idealyst\" }}",
            sdk.name, sdk.version
        )
    });
    ui! {
        if let Some(line) = line {
            view(style = ExampleStyles::root()) { SourceBox(name = "Cargo.toml", code = line) }
        }
        if let Some(register) = register {
            view(style = ExampleStyles::root()) { SourceBox(name = "src/lib.rs", code = register, rust = true) }
        }
    }
}

/// How the SDK works on each platform. One that isn't set says "Not
/// supported", and the page's examples say so there too.
#[component(declarative)]
pub fn Platforms(
    web: Option<String>,
    ios: Option<String>,
    android: Option<String>,
    macos: Option<String>,
    windows: Option<String>,
    linux: Option<String>,
) -> Element {
    ui! {
        view(style = PlatformsStyles::root(), a11y_role = Role::List) {
            PlatformRow(name = "Web", how = web)
            PlatformRow(name = "iOS", how = ios)
            PlatformRow(name = "Android", how = android)
            PlatformRow(name = "macOS", how = macos)
            PlatformRow(name = "Windows", how = windows)
            PlatformRow(name = "Linux", how = linux)
        }
    }
}

component_styles! {
    pub Platforms<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Column,
                border_top_width: 1.0,
                border_top_color: t.color.border(),
            }
        }
    }
}

/// One platform of a [`Platforms`] table.
#[component(declarative)]
pub fn PlatformRow(name: String, how: Option<String>) -> Element {
    ui! {
        view(style = PlatformRowStyles::root(), a11y_role = Role::ListItem) {
            text(style = PlatformRowStyles::name()) { name }
            if let Some(how) = how {
                text(style = PlatformRowStyles::how()) { how }
            } else {
                text(style = PlatformRowStyles::none()) { "Not supported" }
            }
        }
    }
}

component_styles! {
    pub PlatformRow<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Row,
                gap: t.spacing.lg(),
                padding_vertical: t.spacing.md(),
                border_bottom_width: 1.0,
                border_bottom_color: t.color.border(),
            }
        }
        slot name {
            base(t) {
                width: 88.0,
                flex_shrink: 0.0,
                font_size: t.typography.body_size(),
                line_height: 22.0,
                font_weight: FontWeight::Medium,
                color: t.color.text(),
            }
        }
        slot how {
            base(t) {
                flex_grow: 1.0,
                flex_basis: 0.0,
                min_width: 0.0,
                font_size: t.typography.body_size(),
                line_height: 22.0,
                color: t.color.text(),
            }
        }
        slot none { base(t) { font_size: t.typography.body_size(), line_height: 22.0, color: t.color.text_muted() } }
    }
}

/// Public items of the documented crate, by name: `items = "Storage,
/// platform_storage"`. Their signatures and doc comments are read from its
/// source when the docs are built.
#[component]
pub fn Api(#[prop(static)] items: String) -> Element {
    let known = context::page().map(|p| p.entry.page.api).unwrap_or_default();
    let shown: Vec<ApiItem> =
        items.split(',').filter_map(|name| known.iter().find(|i| i.name == name.trim()).copied()).collect();
    ui! {
        view(style = ApiStyles::root()) {
            for item in shown {
                ApiEntry(item = item)
            }
        }
    }
}

/// An item with more members than this folds the rest.
const MEMBERS_SHOWN: usize = 8;

#[component]
fn ApiEntry(#[prop(static, required)] item: ApiItem) -> Element {
    let folds = item.members.len() > MEMBERS_SHOWN;
    let (first, rest) = item.members.split_at(item.members.len().min(MEMBERS_SHOWN));
    let open = signal(false);
    let count = item.members.len();
    let more = ApiStyles::members().fold(idealyst::derived(move || {
        if open.get() { ApiFold::Open } else { ApiFold::Closed }
    }));
    ui! {
        view(style = ApiStyles::item()) {
            Signature(code = item.signature)
            if !item.doc.is_empty() {
                Markup(md = item.doc.to_string(), size = ProseSize::Small)
            }
            if !first.is_empty() {
                view(style = ApiStyles::members()) {
                    for (signature, doc) in first.iter() {
                        ApiMember(signature = *signature, doc = *doc)
                    }
                }
            }
            if folds {
                // Always built, so the page's text is whole for search engines.
                view(style = more, a11y_hidden = move || !open.get()) {
                    for (signature, doc) in rest.iter() {
                        ApiMember(signature = *signature, doc = *doc)
                    }
                }
                pressable(style = ApiStyles::more(), on_click = move || open.set(!open.peek())) {
                    text(style = ApiStyles::more_label()) {
                        move || if open.get() { "Show less".to_string() } else { format!("Show all {count}") }
                    }
                }
            }
        }
    }
}

#[component]
fn ApiMember(#[prop(static)] signature: &'static str, #[prop(static)] doc: &'static str) -> Element {
    ui! {
        view(style = ApiStyles::member()) {
            Signature(code = signature)
            if !doc.is_empty() {
                Markup(md = doc.to_string(), size = ProseSize::Small)
            }
        }
    }
}

#[component]
fn Signature(#[prop(static)] code: &'static str) -> Element {
    let dark = scheme().dark();
    let drawn = move |dark: bool| -> Element {
        code_block(rust::spans(code, &palette(dark))).with_style(ApiStyles::signature()).into()
    };
    ui! {
        if dark.get() { { drawn(true) } } else { { drawn(false) } }
    }
}

component_styles! {
    pub(crate) Api<IdeaThemeRef> {
        slot root { base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.xl() } }
        slot item {
            base(t) {
                flex_direction: FlexDirection::Column,
                gap: t.spacing.sm(),
                padding_top: t.spacing.xl(),
                border_top_width: 1.0,
                border_top_color: t.color.border(),
            }
        }
        slot signature { base(t) { font_family: mono(), font_size: t.typography.body_size(), line_height: 21.0 } }
        slot members {
            base(t) {
                flex_direction: FlexDirection::Column,
                gap: t.spacing.lg(),
                margin_top: t.spacing.xs(),
                padding_left: t.spacing.lg(),
                border_left_width: 2.0,
                border_left_color: t.color.border(),
            }
            variant fold {
                #[default]
                open(_t) {}
                closed(_t) { height: 0.0, margin_top: 0.0, overflow: Overflow::Hidden }
            }
        }
        slot member { base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.xs() } }
        slot more {
            base(t) { padding_vertical: t.spacing.sm(), padding_horizontal: t.spacing.md(), border_radius: t.radius.sm() }
            state hovered(t) { background: t.color.surface_alt() }
        }
        slot more_label { base(t) { font_size: t.typography.body_size(), font_weight: FontWeight::Medium, color: t.color.text() } }
    }
}
