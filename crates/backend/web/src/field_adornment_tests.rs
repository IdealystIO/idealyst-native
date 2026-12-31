//! Real-browser layout and presses of an idea-ui `Field`'s button adornments
//! on a phone (LumiTask #4390): the glyph sits at an icon adornment's inset
//! and the button's hit slop still takes a 44 px press, which the Taffy host
//! test (`a11y_names_and_touch_targets.rs`) can't show for the DOM's own
//! boxes and `elementFromPoint`.
//!
//! The touch floor's `@media` release goes by the window, which here is wider
//! than `Md`, so the test moves the release to `Xl`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_shared::Breakpoint;
use runtime_vocabulary::view;
use runtime_world::World;
use wasm_bindgen_test::*;
use web_glue::dom::Element;

use crate::primitives::hit_slop::tests::{doc, tap};
use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

async fn settle(world: &World) {
    for _ in 0..4 {
        world.flush();
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window().unwrap().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 20).unwrap();
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }
}

const GLYPH: runtime_shared::IconData = runtime_shared::IconData {
    view_box: (24, 24),
    paths: &["M6 6l12 12"],
    fill_rule: runtime_shared::FillRule::NonZero,
    filled: false,
};

#[wasm_bindgen_test]
async fn regression_4390_field_button_glyph_sits_at_the_icons_inset_and_takes_a_44px_press() {
    use idea_ui::{Adornment, Field, FieldSize};

    let width = doc().document_element().unwrap().client_width();
    assert!(width < 1280, "the runner's window must be under Xl to keep the floor on: {width}");

    let app = doc().create_element("div").unwrap();
    if let Some(prior) = doc().get_element_by_id("app") {
        prior.remove();
    }
    app.set_id("app");
    // The app fills the window, as a screen does: slop stays within the
    // app's root, so a point past the field must still be on it.
    app.set_attribute("style", "position:fixed;left:0;top:0;right:0;bottom:0").unwrap();
    doc().body().unwrap().append_child(&app).unwrap();
    crate::scheduler::install_scheduler();
    let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
    crate::install_global_self(&backend);
    let mut registry: Registry<WebBackend> = Registry::new();
    runtime_vocabulary::register_builtins(&mut registry);
    let registry = Rc::new(registry);

    for size in [FieldSize::Sm, FieldSize::Md, FieldSize::Lg] {
        for leading_is_button in [false, true] {
            let world = World::new();
            let presses = Rc::new(Cell::new(0));
            let count = presses.clone();
            let realized = world.enter(|| {
                idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
                idea_ui::touch::set_touch_target_release(Breakpoint::Xl);
                let button = Adornment::labeled_button(GLYPH, "Clear", move || count.set(count.get() + 1));
                let (leading, trailing) = if leading_is_button {
                    (button, Adornment::Icon(GLYPH))
                } else {
                    (Adornment::Icon(GLYPH), button)
                };
                let text = runtime_core::signal(String::new());
                let field = runtime_core::ui! {
                    Field(value = text, size = size, leading = leading, trailing = trailing)
                };
                realize(&backend, &registry, view().child(field).build())
            });
            let root = realized.collect_nodes().pop().expect("one root");
            let host = doc().create_element("div").unwrap();
            host.set_attribute(
                "style",
                "position:fixed;left:60px;top:60px;width:240px;display:flex;flex-direction:column",
            )
            .unwrap();
            host.append_child(&root).unwrap();
            app.append_child(&host).unwrap();
            settle(&world).await;

            let button: Element = host.query_selector("[aria-label=\"Clear\"]").unwrap().expect("the button");
            let shell: Element = button.parent_element().expect("the shell");
            let input: Element = shell.query_selector("input").unwrap().expect("the input");
            let parts = shell.children();
            let first = parts.item(0).unwrap().get_bounding_client_rect();
            let last = parts.item(parts.length() - 1).unwrap().get_bounding_client_rect();
            let shell_box = shell.get_bounding_client_rect();
            let what = format!("{size:?}, leading button: {leading_is_button}");
            assert!(
                ((first.left() - shell_box.left()) - (shell_box.right() - last.right())).abs() < 0.5,
                "{what}: insets {} and {}",
                first.left() - shell_box.left(),
                shell_box.right() - last.right()
            );

            let text_box = input.get_bounding_client_rect();
            let b = button.get_bounding_client_rect();
            let cy = b.top() + b.height() / 2.0;
            // The slop's reach from the box, cut short where the text begins.
            let style = web_glue::dom::window().unwrap().get_computed_style(&button).unwrap().unwrap();
            let hit_min: f64 = style.get_property_value("--iy-hit-min").unwrap().trim_end_matches("px").parse().unwrap();
            let reach = (hit_min - b.width()) / 2.0;
            let gap = if leading_is_button { text_box.left() - b.right() } else { b.left() - text_box.right() };
            let inward = reach.min(gap);
            // 44 px from the text's side outward, each end a pixel in:
            // `elementFromPoint` snaps a half pixel to the next box.
            let (toward_text, outward) = if leading_is_button {
                (b.right() + inward - 1.0, b.right() + inward - 43.0)
            } else {
                (b.left() - inward + 1.0, b.left() - inward + 43.0)
            };
            let cx = b.left() + b.width() / 2.0;
            for (x, y) in [(toward_text, cy), (outward, cy), (cx, cy - 21.0), (cx, cy + 21.0)] {
                let before = presses.get();
                tap(x, y);
                assert_eq!(presses.get(), before + 1, "{what}: a press at ({x}, {y}) presses the button");
            }
            // The text's own box wins over the button's slop.
            let inside = if leading_is_button { text_box.left() + 1.0 } else { text_box.right() - 1.0 };
            let before = presses.get();
            tap(inside, cy);
            assert_eq!(presses.get(), before, "{what}: a press on the text is the input's");

            host.remove();
            world.enter(|| {
                drop(realized);
                idea_ui::touch::set_touch_target_release(idea_ui::touch::TOUCH_TARGET_RELEASE);
            });
        }
    }
    app.remove();
}
