//! A message goes straight into every place text is taken: `ui!` text and
//! interpolation, primitives, idea-ui's required and optional text props,
//! and the labels of plain data. This compiling is most of the test (#4177
//! changed what a message returns).

use std::rc::Rc;

use i18n_demo::t;
use idea_ui::{Alert, Button, Checkbox, Field, IconButton, MenuEntry, SegmentOption, SelectOption, Tab, Textarea, Typography};
use runtime_core::{signal, ui, LiveValue, Reactive};
use runtime_world::World;

#[test]
fn a_message_fills_every_text_slot() {
    let world = World::new();
    world.enter(|| {
        let _app = i18n_demo::app(); // installs the theme
        let value = signal(String::new());
        let on_change: Rc<dyn Fn(String)> = Rc::new(move |v| value.set(v));
        let count = signal(1);
        let hello = t::greeting("Ada");
        let _tree = ui! {
            view {
                text { t::tagline() }
                text { "{hello}!" }
                text(content = t::tagline())
                button(label = t::pick_language(), on_click = || {})
                text_input(value = value, placeholder = t::tagline(), on_change = move |s| value.set(s))
                Typography(content = t::tagline())
                Typography(content = runtime_core::rx!(t::items(count.get()).get()))
                Button(label = t::pick_language(), on_click = || {})
                Alert(title = t::tagline(), body = t::items(3))
                Checkbox(label = t::tagline(), value = signal(false), on_change = |_| {})
                Field(
                    label = t::pick_language(),
                    placeholder = t::tagline(),
                    help = t::tagline(),
                    error = t::tagline(),
                    value = value,
                    on_change = on_change.clone(),
                )
                Textarea(label = t::pick_language(), help = t::tagline(), value = value, on_change = on_change)
                IconButton(label = Some(t::pick_language().get()), on_click = || {})
            }
        };

        // Data, which a handler may build.
        let _ = SelectOption::new("a", t::tagline());
        let _ = Tab::new("a", t::tagline());
        let _ = SegmentOption::new("a", t::tagline());
        let _ = MenuEntry::new(t::tagline(), Rc::new(|| {}));
    });
}

/// It stays live in both kinds of prop and in data.
#[test]
fn a_message_in_a_prop_follows_the_locale() {
    let world = World::new();
    world.enter(|| {
        let required: Reactive<String> = t::pick_language().into();
        let optional: Reactive<Option<String>> = t::pick_language().into();
        let data: LiveValue<Option<String>> = t::pick_language().into();
        assert_eq!(required.get(), "Choose a language");

        t::set_locale(t::Locale::Fr);
        world.flush();
        assert_eq!(required.get(), "Choisissez une langue");
        assert_eq!(optional.get().as_deref(), Some("Choisissez une langue"));
        assert_eq!(data.get().as_deref(), Some("Choisissez une langue"));
    });
}
