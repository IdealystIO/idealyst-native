//! Recipe twins are ordinary editable models. Build each set in memory
//! before touching disk so a conflicting destination leaves no partial app.
use design_model::{Layout, Model, ModelKind, Node, Value, app::App, scaffold, snake_case};
use serde_json::{Value as Json, json};
use std::{collections::BTreeMap, path::Path};

pub fn create(
    root: &Path,
    from: &str,
    name: &str,
    path: &str,
) -> Result<BTreeMap<String, String>, String> {
    scaffold(ModelKind::Screen, name, Layout::Content)?;
    if name == "Self" {
        return Err("choose a different name".into());
    }
    let mut files = BTreeMap::new();
    let mut write = |path: &str, body: String| -> Result<(), String> {
        if !path.ends_with(".json")
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
            || root.join(path).exists()
            || files.insert(path.into(), body).is_some()
        {
            return Err(format!("invalid or existing destination {path}"));
        }
        Ok(())
    };
    if from.ends_with(".json") {
        let text = std::fs::read_to_string(root.join(from)).map_err(|e| e.to_string())?;
        let value: Json = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if value["kind"] == "app" {
            let mut app: App = serde_json::from_value(value).map_err(|e| e.to_string())?;
            app.name = name.into();
            app.resolve(|file| {
                Model::load(&std::fs::read_to_string(root.join(file)).map_err(|e| e.to_string())?)
            })?;
            write(path, app.save())?;
        } else {
            let mut model = Model::load(&text)?;
            model.name = name.into();
            model.output = None;
            if model.kit.is_none() {
                model.format = design_model::FORMAT;
                model.kit = Some(design_model::stock::KIT.into());
                model.project_components = model
                    .tree
                    .walk()
                    .into_iter()
                    .filter_map(|n| n.c.as_ref())
                    .filter(|path| design_model::stock::is_project_path(path))
                    .cloned()
                    .collect();
            }
            write(path, model.save())?;
        }
    } else {
        let (nav, title, routes): (_, _, &[(&str, &str, &str)]) = match from {
            "app_shell_sidebar" => (
                "stack",
                None,
                &[
                    ("overview", "/", "Overview"),
                    ("projects", "/projects", "Projects"),
                    ("settings", "/settings", "Settings"),
                ],
            ),
            "app_shell_tabs" => (
                "swap",
                Some("Acme"),
                &[
                    ("home", "/", "Home"),
                    ("activity", "/activity", "Activity"),
                    ("profile", "/profile", "Profile"),
                ],
            ),
            "list_detail_adaptive" => (
                "stack",
                None,
                &[
                    ("projects", "/", "Projects"),
                    ("atlas", "/projects/atlas", "Atlas"),
                    ("beacon", "/projects/beacon", "Beacon"),
                    ("missing", "/projects/nope", "Not found"),
                ],
            ),
            "collection_states" => (
                "stack",
                None,
                &[
                    ("customers", "/", "Customers"),
                    ("empty", "/empty", "Empty"),
                    ("error", "/error", "Error"),
                ],
            ),
            _ => ("swap", None, &[]),
        };
        if routes.is_empty() {
            write(path, screen(from, name, "")?.save())?;
        } else {
            let mut entries = Vec::new();
            for &(id, url, label) in routes {
                let child = format!("{name}{}{}", &id[..1].to_uppercase(), &id[1..]);
                let file = format!("design/{}.screen.json", snake_case(&child));
                write(&file, screen(from, &child, id)?.save())?;
                entries.push(json!({"id":id,"path":url,"label":label,"screen":file}));
            }
            let app:App=serde_json::from_value(json!({"kind":"app","format":design_model::FORMAT,"kit":design_model::stock::KIT,"name":name,"navigator":nav,"sidebar_title":title,"routes":entries})).map_err(|e|e.to_string())?;
            write(path, app.save())?;
        }
    }
    Ok(files)
}

fn text(id: &str, s: &str) -> Node {
    Node::component(id, "idea_ui::Typography").with_prop("content", Value::Text(s.into()))
}
fn section(id: &str, s: &str) -> Node {
    Node::component(id, "idea_ui_layout::Section").with_prop("title", Value::Text(s.into()))
}
fn button(id: &str, s: &str) -> Node {
    let b = Node::component(id, "idea_ui::Button").with_prop("label", Value::Text(s.into()));
    if id.starts_with("open_") || matches!(id, "forgot" | "create_account" | "download" | "delete")
    {
        b.with_prop("variant", Value::Choice("outlined".into()))
    } else {
        b
    }
}
fn field(id: &str, label: &str) -> Node {
    Node::component(&format!("{id}_field"), "idea_ui::Field")
        .with_prop("label", Value::Text(label.into()))
        .with_prop("value", Value::Bind(id.into()))
}
fn state(id: &str) -> Json {
    json!({"id":id,"type":"String","init":{"text":""}})
}

fn screen(recipe: &str, name: &str, route: &str) -> Result<Model, String> {
    let layout = if recipe == "list_detail_adaptive" {
        Layout::SplitNav
    } else {
        Layout::Content
    };
    let mut m = scaffold(ModelKind::Screen, name, layout)?;
    let mut states = Vec::new();
    let mut handlers = Vec::new();
    let (title, children) = match recipe {
        "settings_form" => {
            states.extend([
                state("display_name"),
                state("email"),
                json!({"id":"updates","type":"bool","init":{"bool":true}}),
                json!({"id":"confirm","type":"bool","init":{"bool":false}}),
            ]);
            handlers.push(json!({"id":"toggle_confirm","do":[{"toggle":"confirm"}]}));
            let toggle = Value::Handler("toggle_confirm".into());
            m.tree.children.push(
                Node::component("dialog", "idea_ui_layout::Dialog")
                    .with_prop("open", Value::Read("confirm".into()))
                    .with_prop("title", Value::Text("Delete this workspace?".into()))
                    .with_prop("on_close", toggle.clone())
                    .with_region(
                        "body",
                        text("warning", "Every project and member will be removed."),
                    )
                    .with_region(
                        "footer",
                        button("confirm_button", "Delete for good")
                            .with_prop("tone", Value::Choice("danger".into()))
                            .with_prop("on_click", toggle.clone()),
                    ),
            );
            (
                "Settings",
                vec![
                    section("profile", "Profile")
                        .with_child(
                            Node::component("fields", "idea_ui_layout::FieldGrid")
                                .with_prop("columns", Value::Number(2.))
                                .with_child(field("display_name", "Display name"))
                                .with_child(field("email", "Email")),
                        )
                        .with_child(button("save", "Save profile")),
                    section("notifications", "Notifications")
                        .with_prop(
                            "subtitle",
                            Value::Text("Changes here apply immediately.".into()),
                        )
                        .with_child(
                            Node::component("switch", "idea_ui::Switch")
                                .with_prop("value", Value::Bind("updates".into()))
                                .with_prop("label", Value::Text("Product updates".into())),
                        ),
                    section("danger", "Danger zone").with_child(
                        button("delete", "Delete workspace")
                            .with_prop("tone", Value::Choice("danger".into()))
                            .with_prop("on_click", toggle),
                    ),
                ],
            )
        }
        "sign_in" => {
            states.extend([state("email"), state("password")]);
            (
                "Acme",
                vec![
                    section("credentials", "Sign in to Acme")
                        .with_child(field("email", "Email"))
                        .with_child(
                            field("password", "Password").with_prop("secure", Value::Bool(true)),
                        )
                        .with_child(button("submit", "Sign in"))
                        .with_child(button("forgot", "Forgot password?"))
                        .with_child(button("create_account", "Create an account")),
                ],
            )
        }
        "brand_module" => (
            "Acme",
            vec![
                section("plan", "Starter")
                    .with_child(text("intro", "Your brand drives every surface."))
                    .with_child(button("create", "Create project")),
            ],
        ),
        "page_layout" => (
            "Billing",
            vec![
                text("description", "Plan and invoices for your workspace"),
                section("plan", "Current plan")
                    .with_child(text("tier", "Team"))
                    .with_child(button("change", "Change plan")),
                section("invoices", "Invoices").with_child(button("download", "Download the PDF")),
            ],
        ),
        "dashboard" => {
            let mut grid = Node::component("metrics", "idea_ui_layout::StatGrid");
            for (id, label, value) in [
                ("open", "Open invoices", "$12,480"),
                ("overdue", "Overdue", "3"),
                ("projects", "Active projects", "14"),
                ("customers", "New customers", "6"),
            ] {
                grid.children.push(
                    Node::component(id, "idea_ui::Card")
                        .with_child(text(&format!("{id}_label"), label))
                        .with_child(text(&format!("{id}_value"), value)),
                );
            }
            (
                "Overview",
                vec![
                    grid,
                    section("attention", "Needs attention").with_child(
                        Node::component("accounts", "idea_ui::List")
                            .with_child(
                                Node::component("contoso", "idea_ui::ListItem")
                                    .with_prop("label", Value::Text("Contoso".into())),
                            )
                            .with_child(
                                Node::component("fabrikam", "idea_ui::ListItem")
                                    .with_prop("label", Value::Text("Fabrikam".into())),
                            ),
                    ),
                    section("activity", "Recent activity")
                        .with_child(text("payment", "Invoice paid by Northwind")),
                    button("export", "Export"),
                ],
            )
        }
        "app_shell_sidebar" => {
            let (heading, subtitle) = match route {
                "overview" => ("Overview", "What needs your attention today."),
                "projects" => ("Projects", "Everything your team is working on."),
                _ => ("Settings", "Notifications, members and billing."),
            };
            (
                "Acme",
                vec![section("destination", heading).with_child(text("subtitle", subtitle))],
            )
        }
        "app_shell_tabs" => {
            let (heading, subtitle) = match route {
                "home" => ("Good morning", "Here's what's happening today."),
                "activity" => ("Activity", "Nothing new since yesterday."),
                _ => ("Profile", "Your account and preferences."),
            };
            (heading, vec![text("subtitle", subtitle)])
        }
        "list_detail_adaptive" => {
            let first = m.tree.find_mut("first").unwrap();
            first.children.push(button("new", "New project"));
            for (id, label) in [("atlas", "Atlas"), ("beacon", "Beacon")] {
                handlers.push(json!({"id":id,"do":[{"navigate":id}]}));
                first.children.push(
                    button(&format!("open_{id}"), label)
                        .with_prop("on_click", Value::Handler(id.into())),
                );
            }
            let detail = match route {
                "projects" => text("prompt", "Select a project"),
                "atlas" => section("detail", "Atlas").with_child(text("tasks", "Launch checklist")),
                "beacon" => section("detail", "Beacon").with_child(text("tasks", "Design review")),
                _ => text("missing", "Project not found"),
            };
            let split = m.tree.find_mut("split").unwrap();
            split
                .props
                .insert("open".into(), Value::Bool(route != "projects"));
            split.find_mut("second").unwrap().children.push(detail);
            ("Projects", Vec::new())
        }
        "collection_states" => {
            states.push(state("query"));
            let preview = match route {
                "error" => json!({"failed":"Offline"}),
                "empty" => json!({"rows":[]}),
                _ => json!({"rows":["Northwind · Enterprise","Contoso · Team"]}),
            };
            m.resources.push(serde_json::from_value(json!({"id":"customers","query":"query","fetch":"load_customers","preview":preview,"blank":"No customers yet","failed_title":"Couldn't load customers","retry_label":"Try again","no_match":"No matching customers"})).unwrap());
            let list:Node=serde_json::from_value(json!({"id":"states","c":"idea_ui_layout::ListStates","resource":"customers","regions":{"rows":{"id":"list","c":"idea_ui::List","children":[{"id":"entries","for":"customers","as":"customer","key":"self","children":[{"id":"row","c":"idea_ui::ListItem","props":{"label":{"read":"customer"}}}]}]}}})).unwrap();
            (
                "Customers",
                vec![
                    button("add", "Add customer"),
                    field("query", "Search customers"),
                    list,
                ],
            )
        }
        _ => {
            return Err(format!(
                "unknown recipe {recipe}. Use vocabulary kind recipe or a model file ending in .json."
            ));
        }
    };
    if recipe == "brand_module" {
        // Light ramp and radii from the embedded brand_module recipe.
        m.theme = Some(
            serde_json::from_value(json!({
                "base": "light",
                "tokens": {
                    "intent.primary.border": {
                        "color": "#1d4fd8"
                    },
                    "intent.primary.fg": {
                        "color": "#1d4fd8"
                    },
                    "intent.primary.soft_bg": {
                        "color": "#eaf0ff"
                    },
                    "intent.primary.soft_text": {
                        "color": "#1d4fd8"
                    },
                    "intent.primary.solid_bg": {
                        "color": "#2f6bff"
                    },
                    "intent.primary.solid_text": {
                        "color": "#ffffff"
                    },
                    "radius.lg": {
                        "px": 14.0
                    },
                    "radius.md": {
                        "px": 10.0
                    },
                    "radius.sm": {
                        "px": 6.0
                    }
                }
            }))
            .unwrap(),
        );
    }
    m.state = serde_json::from_value(json!(states)).unwrap();
    m.handlers = serde_json::from_value(json!(handlers)).unwrap();
    m.tree
        .find_mut("header")
        .unwrap()
        .props
        .insert("title".into(), Value::Text(title.into()));
    if let Some(body) = m.tree.find_mut("body") {
        body.children = children;
    }
    Ok(m)
}
