//! Emit an AppFrame around a native navigator. Each destination is a
//! separately generated sibling, so regenerating the frame preserves slots.
use design_model::{
    app::{App, Navigator},
    snake_case, Vocabulary,
};

pub(super) fn navigates(m: &design_model::Model) -> bool {
    m.handlers
        .iter()
        .flat_map(|h| &h.actions)
        .any(|a| matches!(a, design_model::Action::Navigate { .. }))
}

pub fn generate_app(
    app: &App,
    models: &[design_model::Model],
    vocab: &Vocabulary,
    source: &str,
) -> String {
    let swap = app.navigator == Navigator::Swap;
    let (builder, context, verb, history) = if swap {
        (
            "swap_navigator",
            "SwapNav",
            "select",
            "\n        .back_history(true)",
        )
    } else {
        ("stack_navigator", "StackNav", "push", "")
    };
    let mut imports = String::new();
    let mut screens = String::new();
    let mut arms = String::new();
    let mut tabs = String::new();
    for (r, m) in app.routes.iter().zip(models) {
        let route = format!("Route::<()>::new({:?}, {:?})", r.id, r.path);
        let component = &m.name;
        imports+=&format!("use super::{}::{component};\n",snake_case(component));
        // The layout and the screen are separate scopes. Capture the
        // dispatcher at registration so a deep-linked screen gets it too.
        if navigates(m) {
            screens+=&format!("\n        .screen({route}, {{ let go = go.clone(); move |_| ui! {{ {component}(__navigate = Some(go.clone())) }} }})");
        } else {
            screens += &format!("\n        .screen({route}, |_| ui! {{ {component}() }})");
        }
        arms += &format!("            {:?} => handle.{verb}(&{route}, ()),\n", r.id);
        tabs += &format!(
            "                Tab::new({:?}, {:?}.to_string()),\n",
            r.id, r.label
        );
    }
    let title = app.sidebar_title.as_ref().map(|s| format!(", sidebar_title = Some({s:?}.to_string())")).unwrap_or_default();
    let root = &app.routes[0];
    format!(
        r#"{mark} from {source}: edit the model, not this file.

use {surface}::{{component, inject, rx, signal, ui, Element, Ref, Route}};
use runtime_vocabulary::{{builders::{{navigator_outlet, {builder}}}, prims::{{NavHandle, {context}}}}};
use std::rc::Rc;
{imports}
{frame}

#[component]
pub fn {name}() -> Element {{
    let slot = Ref::<NavHandle>::new();
    let go: Rc<dyn Fn(&str)> = Rc::new(move |id| {{
        let Some(handle) = slot.get() else {{ return }};
        match id {{
{arms}            "back" => handle.pop(),
            _ => unreachable!("checked route"),
        }}
    }});
    let builder = {builder}(&Route::<()>::new({id:?}, {path:?})){history}{screens}
        .on_handle(move |handle| slot.fill(handle))
        .layout(move || {{
            let nav = inject::<{context}>().expect("navigator layout");
            let active = nav.active_route;
            let navigate = go.clone();
            let tabs = signal(vec![
{tabs}            ]);
            let outlet = navigator_outlet().build();
            ui! {{
                {name}RouteFrame(tabs = tabs, active = rx!(active.get().to_string()), navigate = navigate, swap = {swap}{title}) {{
                    outlet
                }}
            }}
        }});
    ui! {{ builder.build() }}
}}
"#,
        mark = super::GENERATED_MARK,
        surface = vocab.surface(),
        frame = super::FRAME
            .replace("RouteFrame", &format!("{}RouteFrame", app.name))
            .replace("runtime_core::", &format!("{}::", vocab.surface())),
        name = app.name,
        id = root.id,
        path = root.path
    )
}
