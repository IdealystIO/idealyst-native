//! A single AppFrame navigator. Screen files stay independently editable.
use crate::{Action, FORMAT, Model, ModelKind, snake_case};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<crate::stock::Theme>,
    pub kind: AppKind,
    pub name: String,
    pub navigator: Navigator,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub sidebar_title: Option<String>,
    pub routes: Vec<Route>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppKind {
    App,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Navigator {
    Swap,
    Stack,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub id: String,
    pub path: String,
    pub label: String,
    pub screen: String,
}

impl App {
    /// Apply a batch before resolving its references and saving it.
    pub fn edit(&self, ops: Vec<serde_json::Value>) -> Result<Self, String> {
        let mut raw = serde_json::json!(self);
        for (i, op) in ops.into_iter().enumerate() {
            let Some(field @ ("routes" | "navigator" | "sidebar_title" | "name" | "kit" | "theme")) = op["field"].as_str() else {
                return Err(format!("op {i}: app fields are routes, navigator, sidebar_title, name, kit and theme"));
            };
            if op["op"] != "set_file" {
                return Err(format!("op {i}: use set_file for app edits"));
            }
            if field == "kit" {
                raw["format"] = serde_json::json!(crate::FORMAT);
            }
            raw[field] = op["value"].clone();
        }
        serde_json::from_value(raw).map_err(|e| e.to_string())
    }

    pub fn save(&self) -> String {
        serde_json::to_string_pretty(self).unwrap() + "\n"
    }

    pub fn route(&self, key: Option<&str>) -> Result<&Route, String> {
        match key {
            None => self
                .routes
                .first()
                .ok_or_else(|| "app needs a root route".into()),
            Some(k) => self
                .routes
                .iter()
                .find(|r| r.path == k || r.id == k)
                .ok_or_else(|| format!("unknown route {k:?}")),
        }
    }

    /// Resolve each project-relative file once, in navigator order.
    pub fn resolve(
        &self,
        mut load: impl FnMut(&str) -> Result<Model, String>,
    ) -> Result<Vec<Model>, String> {
        if !matches!(self.format, 1 | FORMAT) {
            return Err(format!("unsupported app format {}", self.format));
        }
        let valid = |s: &str| {
            s.starts_with(|c: char| c.is_ascii_uppercase())
                && s.chars().all(|c| c.is_ascii_alphanumeric())
                && s != "Self"
        };
        if !valid(&self.name) {
            return Err("expected PascalCase app name".into());
        }
        self.route(None)?;
        let mut keys = BTreeSet::new();
        let mut modules = BTreeSet::from([snake_case(&self.name)]);
        let mut screens = Vec::new();
        for r in &self.routes {
            if r.id.is_empty()
                || r.id == "back"
                || !r.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                || r.label.trim().is_empty()
                || !r.path.starts_with('/')
                || (r.path != "/"
                    && r.path[1..].split('/').any(|p| {
                        p.is_empty()
                            || !p
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                    }))
                || !keys.insert(&r.id)
                || !keys.insert(&r.path)
            {
                return Err(format!("invalid or duplicate route {} ({})", r.id, r.path));
            }
            if !r.screen.ends_with(".json")
                || r.screen.split('/').any(|p| matches!(p, "" | "." | ".."))
            {
                return Err(format!("invalid screen path {}", r.screen));
            }
            let screen = load(&r.screen).map_err(|e| format!("{}: {e}", r.screen))?;
            let module = snake_case(&screen.name);
            if screen.kind != ModelKind::Screen
                || !valid(&screen.name)
                || screen.output_path() != format!("src/design/{module}.rs")
                || !modules.insert(module)
            {
                return Err(format!(
                    "{}: expected a distinct screen module in src/design",
                    r.screen
                ));
            }
            for a in screen.handlers.iter().flat_map(|h| &h.actions) {
                if let Action::Navigate { navigate } = a {
                    if navigate != "back" && !self.routes.iter().any(|dest| &dest.id == navigate) {
                        return Err(format!(
                            "{}: unknown navigation target {navigate:?}",
                            r.screen
                        ));
                    }
                }
            }
            screens.push(screen)
        }
        Ok(screens)
    }
}
