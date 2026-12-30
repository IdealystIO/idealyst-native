//! A format-3 app's pages for static publish (website-builder WP-6's
//! `export_site`, through design-host's `export_site_v3`).
//!
//! [`Pages`] holds an app's routes, its definitions, its token set and
//! themes as saved JSON, so it is `Send + Sync` and each page renders on
//! its own thread from its own copy. [`Pages::page`] runs inside the
//! page's world: it installs the app's starting theme the way
//! [`crate::theme::install`] does at run time (the starting mode, and
//! every mode as a palette, so the page carries a `prefers-color-scheme`
//! block for light and dark and follows the reader's OS with no script),
//! then draws the route's screen in still mode.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use design_manifest::Manifest;
use design_model::v3::{self, App, Definition, Library, Theme, TokenSet};
use runtime_core::Element;

use super::{Host, Interpreter, Revision};

/// A format-3 app, ready to render page by page.
pub struct Pages {
    app: App,
    /// Every definition by component path, saved.
    definitions: BTreeMap<String, String>,
    /// Route id → the path of its screen's definition.
    screens: BTreeMap<String, String>,
    tokens: Option<String>,
    /// Theme files as (name, saved JSON), in the app's order.
    themes: Vec<(String, String)>,
    manifest: String,
}

impl Pages {
    /// `app`'s pages. `definitions` holds every definition the screens
    /// use, by component path; each route's `screen` file must be one of
    /// them (its key may be the file path). `tokens` and `themes` are the
    /// app's token set and theme files, by project path, as the app names
    /// them. Fails, naming the file, when the app or a file it names is
    /// missing or doesn't load, or when any definition fails its check.
    pub fn new(
        app: &App,
        definitions: &BTreeMap<String, Definition>,
        files: &BTreeMap<String, String>,
        manifest: &Manifest,
    ) -> Result<Pages, String> {
        let mut screens = BTreeMap::new();
        for r in &app.routes {
            if !definitions.contains_key(&r.screen) {
                return Err(format!("route `{}`: no definition `{}`", r.id, r.screen));
            }
            screens.insert(r.id.clone(), r.screen.clone());
        }
        let read = |path: &String| files.get(path).cloned().ok_or_else(|| format!("{path}: not in the request"));
        let tokens = app.tokens.as_ref().map(read).transpose()?;
        let mut themes = Vec::new();
        for path in &app.themes {
            let json = read(path)?;
            let theme = Theme::load(&json).map_err(|e| format!("{path}: {e}"))?;
            themes.push((theme.name.clone(), json));
        }
        let pages = Pages {
            app: app.clone(),
            definitions: definitions.iter().map(|(k, d)| (k.clone(), d.save())).collect(),
            screens,
            tokens,
            themes,
            manifest: serde_json::to_string(manifest).expect("a manifest serializes"),
        };
        // Check every screen now, so a bad app fails before any page.
        for r in &app.routes {
            pages.revision(&r.id)?;
        }
        Ok(pages)
    }

    /// The app this renders.
    pub fn app(&self) -> &App {
        &self.app
    }

    fn manifest(&self) -> Manifest {
        serde_json::from_str(&self.manifest).expect("a saved manifest loads")
    }

    /// The revision that draws route `id`, with the app's starting theme.
    pub fn revision(&self, id: &str) -> Result<Revision, String> {
        let screen = self.screens.get(id).ok_or_else(|| format!("unknown route `{id}`"))?;
        let definitions = self
            .definitions
            .iter()
            .map(|(k, json)| Definition::load(json).map(|d| (k.clone(), d)).map_err(|e| format!("{k}: {e}")))
            .collect::<Result<_, _>>()?;
        let theme = match self.starting_theme() {
            Some(name) => {
                let tokens = self.tokens.as_ref().ok_or("an app with themes names its token set")?;
                let set = TokenSet::load(tokens)?;
                let mut lib = Library::new();
                for (_, json) in &self.themes {
                    lib.add(Theme::load(json)?, set.clone());
                }
                let (resolved, diags) = v3::resolve(&name, &lib, &self.manifest());
                if design_model::has_errors(&diags) {
                    let errs: Vec<String> = diags.iter().filter(|d| d.severity == design_model::Severity::Error).map(|d| d.message.clone()).collect();
                    return Err(format!("theme `{name}`: {}", errs.join("; ")));
                }
                resolved
            }
            None => None,
        };
        let routes = self.app.routes.iter().map(|r| (r.id.clone(), r.path.clone())).collect();
        Ok(Revision { definitions, root: screen.clone(), theme, routes, natives: BTreeMap::new() })
    }

    /// `default_theme`, else the first listed theme (as `App` reads it).
    fn starting_theme(&self) -> Option<String> {
        self.app.default_theme.clone().or_else(|| self.themes.first().map(|(name, _)| name.clone()))
    }

    /// Route `id`'s page, drawn in still mode. Runs inside the page's
    /// world, so it installs the theme itself.
    pub fn page(&self, id: &str, notes: Rc<RefCell<Vec<String>>>) -> Element {
        let rev = self.revision(id).unwrap_or_else(|e| panic!("{e}"));
        if let Some(theme) = &rev.theme {
            let live = crate::theme::LiveTheme::new(theme, &self.manifest()).unwrap_or_else(|e| panic!("{e}"));
            // The handle only switches modes later; a static page has no
            // later.
            let _ = crate::theme::install(live);
        }
        let interp = Interpreter::still(rev, Rc::new(self.manifest()), &Host::default(), notes)
            .unwrap_or_else(|problems| panic!("{}", problems.join("\n")));
        interp.root(&BTreeMap::new())
    }
}
