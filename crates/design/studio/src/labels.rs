//! The studio's words ([`DesignLabels`]), English by default. Interpolated
//! ones are functions, so a translation controls the word order. The
//! Images panel's words are [`crate::AssetsLabels`], the theme surfaces'
//! [`crate::ThemeLabels`].

use std::rc::Rc;

macro_rules! labels {
    (
        $(#[$meta:meta])*
        words { $($(#[$wmeta:meta])* $word:ident = $english:expr,)* }
        named { $($(#[$nmeta:meta])* $name:ident: $ty:ty = $make:expr,)* }
    ) => {
        $(#[$meta])*
        #[derive(Clone)]
        pub struct DesignLabels {
            $($(#[$wmeta])* pub $word: String,)*
            $($(#[$nmeta])* pub $name: $ty,)*
        }

        impl DesignLabels {
            /// The English words.
            pub fn english() -> Self {
                DesignLabels {
                    $($word: $english.into(),)*
                    $($name: $make,)*
                }
            }
        }
    };
}

/// A word made from a name, a path or a message.
type Text1 = Rc<dyn Fn(&str) -> String>;
type Text2 = Rc<dyn Fn(&str, &str) -> String>;
type Count = Rc<dyn Fn(usize) -> String>;
type Number = Rc<dyn Fn(u64) -> String>;

labels! {
    /// Every word the studio shows or gives assistive technology.
    words {
        // File list (UI-2).
        files = "Files",
        images = "Images",
        filter_placeholder = "Find a design",
        clear_filter = "Clear the filter",
        apps = "Apps",
        screens = "Screens",
        components = "Components",
        themes = "Themes",
        cant_read = "Can't read",
        format_mark_tooltip = "The design tools read format 3 only",
        error_mark = "Error",
        json_mark = "JSON",
        json_mark_tooltip = "This project's components are Rust. Generate this one, then delete the JSON file.",
        changed_mark = "Changed since you opened it",
        rust_mark = "Rust",
        rust_mark_tooltip = "Written in Rust, so its parts can't be opened here",
        follow = "Follow edits",
        follow_tooltip = "Opens each design as your agent writes it.",
        no_designs_title = "No designs yet",
        no_designs_body = "Ask your agent to design a screen or a component. It shows here as soon as the file is written.",
        clear_search = "Clear search",
        unreachable_title = "Can't reach the preview server",
        unreachable_body = "It runs with your agent's session. This page reconnects by itself.",
        try_again = "Try again",
        first_500 = "Showing the first 500 files.",
        // Stage (UI-3, UI-4).
        phone = "Phone",
        desktop = "Desktop",
        fit = "Fit",
        custom = "Custom",
        pick_title = "Pick a design",
        pick_body = "Choose one from the list. It redraws each time your agent saves it.",
        empty_title = "Nothing to draw yet",
        empty_body = "Ask your agent: “Design a settings screen.” It opens here by itself.",
        renderer_title = "The preview can't start",
        last_good_title = "Showing the last good save",
        // Footer (UI-5, UI-6).
        show_files = "Show files",
        hide_files = "Hide files",
        show_settings = "Show settings",
        hide_settings = "Hide settings",
        both = "Both",
        custom_width = "Custom width in pixels",
        px = "px",
        disconnected = "Disconnected · retrying",
        disconnected_tooltip = "The preview server stopped answering. It runs with your agent's session.",
        no_frames = "A theme has no frames. Open a design to see it in use.",
        route = "Route",
        mode = "Mode",
        theme = "Theme",
        system = "System",
        light = "Light",
        dark = "Dark",
        light_and_dark = "Light + dark",
        // Settings pane (UI-1) and theme pages.
        settings = "Settings",
        close_settings = "Close settings",
        props_tab = "Props",
        theme_tab = "Theme",
        // Copy for your agent (UI-14).
        copy = "Copy for your agent",
        copied = "Copied",
        copy_failed = "Couldn't copy. Select it here:",
        go_back = "Go back",
    }
    named {
        /// The Images panel's words (UI-12).
        assets: crate::assets::AssetsLabels = crate::assets::AssetsLabels::english(),
        /// The settings pane's props, events and event log (UI-7 to UI-9).
        props: crate::design3::PropsLabels = crate::design3::PropsLabels::english(),
        /// What the page says of the project's own renderer (UI-15).
        project: crate::project_renderer::ProjectLabels = crate::project_renderer::ProjectLabels::english(),
        /// The Theme tab's and theme pages' words (UI-10, UI-11).
        theme_words: crate::theme_page::ThemeLabels = crate::theme_page::ThemeLabels::english(),
        /// A route's option, from its label and path.
        route_option: Text2 = Rc::new(|label, path| format!("{label} · {path}")),
        /// A list mark's tag for an older format, and its stage state.
        format_tag: Number = Rc::new(|n| format!("Format {n}")),
        /// The `Error` tag's tooltip.
        errors_tooltip: Count = Rc::new(|n| format!("{n} error(s)")),
        /// A dependency crate's heading and its tooltip, from its package
        /// and version.
        crate_heading: Rc<dyn Fn(&str, usize) -> String> = Rc::new(|name, n| format!("{name} · {n}")),
        crate_tooltip: Text2 = Rc::new(|package, version| format!("{package} {version}")),
        /// The list's no-match line.
        no_match: Text1 = Rc::new(|q| format!("No design matches “{q}”")),
        /// A frame's caption, from its parts (name, mode, width, percent),
        /// those that apply.
        caption: Rc<dyn Fn(&[&str]) -> String> = Rc::new(|parts| parts.join(" · ")),
        opening: Text1 = Rc::new(|name| format!("Opening {name}")),
        format_title: Rc<dyn Fn(&str, u64) -> String> = Rc::new(|name, n| format!("{name} is a format {n} design")),
        format_body: Rc<String> = Rc::new("The design tools read format 3 only. Ask your agent to make it again with design_new.".into()),
        removed_title: Text1 = Rc::new(|name| format!("{name} was deleted or moved")),
        removed_body: Text1 = Rc::new(|path| format!("{path} is gone. Pick another design.")),
        never_drawn_title: Text1 = Rc::new(|name| format!("{name} can't be drawn yet")),
        draws_nothing: Text1 = Rc::new(|name| format!("{name} draws nothing with these props.")),
        and_more: Count = Rc::new(|n| format!("and {n} more")),
        warnings: Count = Rc::new(|n| if n == 1 { "1 warning".into() } else { format!("{n} warnings") }),
        open_file: Text1 = Rc::new(|name| format!("Open {name}")),
        opened: Text1 = Rc::new(|name| format!("Opened {name}")),
    }
}

impl Default for DesignLabels {
    fn default() -> Self {
        Self::english()
    }
}

impl PartialEq for DesignLabels {
    /// Labels are set once for the page; nothing rebuilds for them.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
