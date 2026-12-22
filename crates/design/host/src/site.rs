//! `export_site`: an app's routes rendered to a folder of static HTML.
//!
//! Each route renders over SSR on its own 32 MiB-stack thread, as
//! [`crate::render`] does: a fresh world and theme per page, like a fresh
//! request, with a panic caught and mapped to the node that broke. The
//! page is written as a whole document ([`backend_ssr::render_document_with`])
//! at the route's static-export path (`/` → `index.html`, `/pricing` →
//! `pricing/index.html`), with no bundle script, so the page's text and
//! links are HTML before any script runs, and SSR's hydration anchors stay
//! in so a client could hydrate it later.
//!
//! Output is all or nothing. Pages render into a sibling `<out>.tmp-<pid>`
//! folder, and only once every page is written does that folder replace
//! `out`. A failed export removes its temp folder and leaves the previous
//! output as it was.
//!
//! What the export loop needs from a model is one call: [`PageSource::page`],
//! a route to its element. Two sources implement it: format-3 apps
//! ([`design_live::v3::Pages`], through [`export_site_v3`]), drawn by the
//! interpreter's still mode with the app's theme installed per page, and
//! format-2 screens ([`StillScreens`], design-live's still walker) until
//! format 2 is removed. Both go through the same loop, file layout and
//! swap.
//!
//! A page's metadata is its route's label as the title. Site-wide metadata
//! (title template, description, share image, canonical links, `lang`,
//! robots), the site files (`404.html`, `sitemap.xml`, `robots.txt`,
//! redirects) and the layout around each page come from the app's site
//! block, which the app format doesn't have yet.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use design_live::walk::Walker;
use design_model::app::{App, Route};
use design_model::{Model, Vocabulary};
use runtime_core::Element;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::render::{RenderRequest, ThemeChoice};

/// Builds each route's page. Called on the page's render thread, inside
/// its world, after the theme is installed and the route's metadata set.
pub trait PageSource: Send + Sync + 'static {
    /// The route's page. `notes` collects what the page can't show as the
    /// app will (a slot's value, a `code` node).
    fn page(&self, route: &Route, notes: Rc<RefCell<Vec<String>>>) -> Element;

    /// The node that most likely broke a failed render of `route`, when
    /// one can be singled out.
    fn culprit(&self, _route: &Route) -> Option<String> {
        None
    }
}

/// Format-2 screen models, each built once by design-live's still walker:
/// state made once as real signals, handlers attaching no-ops. Temporary,
/// until format-3 models render through the interpreter's still mode.
pub struct StillScreens {
    /// Each route's screen model, saved, by route id. Models are loaded
    /// again on the render thread, which owns its own copy.
    screens: HashMap<String, String>,
    vocab: Vocabulary,
    install_theme: fn(),
}

impl StillScreens {
    /// The app's screens from `models` (project path → model JSON). Fails,
    /// naming the path, when a route's screen is missing or doesn't load,
    /// or the app itself is invalid.
    pub fn new(app: &App, models: &BTreeMap<String, Json>, vocab: Vocabulary, install_theme: fn()) -> Result<Self, String> {
        let loaded = app.resolve(|path| {
            let json = models.get(path).ok_or_else(|| "no such model in the request".to_string())?;
            Model::load(&json.to_string())
        })?;
        let screens = app.routes.iter().zip(loaded).map(|(r, m)| (r.id.clone(), m.save())).collect();
        Ok(StillScreens { screens, vocab, install_theme })
    }

    fn model(&self, route: &Route) -> Model {
        Model::load(&self.screens[&route.id]).expect("a saved model loads")
    }
}

impl PageSource for StillScreens {
    fn page(&self, route: &Route, notes: Rc<RefCell<Vec<String>>>) -> Element {
        let walker = Walker::still(Rc::new(self.model(route)), Rc::new(self.vocab.clone()), &BTreeMap::new(), notes);
        let tree = walker.model().tree.clone();
        walker.node(&tree, &HashMap::new())
    }

    fn culprit(&self, route: &Route) -> Option<String> {
        // SSR's own viewport, so the search sees the export's layout.
        let request = RenderRequest { width: 1280.0, height: 800.0, theme: ThemeChoice::App, state: BTreeMap::new() };
        crate::render::culprit(&self.model(route), &self.vocab, self.install_theme, &request)
    }
}

/// One written page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageReport {
    /// The route's path (`/pricing`).
    pub path: String,
    /// The file, relative to the output folder (`pricing/index.html`).
    pub file: String,
    pub bytes: u64,
    /// How long the page took to render and write.
    pub ms: u64,
}

/// A finished export.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportReport {
    /// One entry per route, in the app's route order.
    pub pages: Vec<PageReport>,
    pub total_bytes: u64,
    pub ms: u64,
    /// What the pages couldn't show as the app will, one line per note,
    /// prefixed with the route's path.
    pub notes: Vec<String>,
}

/// A failed export. Nothing in the output folder changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportError {
    /// The route whose render failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// The node that most likely broke it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// The file or folder an I/O error was about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
}

impl ExportError {
    fn io(path: &Path, e: std::io::Error) -> Self {
        ExportError { route: None, node: None, path: Some(path.display().to_string()), message: e.to_string() }
    }
}

/// Render every route of `app` from `source` and write the site to `out`,
/// an absolute folder path. `install_theme` runs first in every page's
/// world.
pub fn export_site(app: &App, source: Arc<dyn PageSource>, install_theme: fn(), out: &Path) -> Result<ExportReport, ExportError> {
    export_routes(&app.routes, source, install_theme, out)
}

/// A format-3 app's pages: [`PageSource`] over the interpreter's still
/// mode. Each page installs the app's starting theme itself (its modes as
/// palettes, so a page follows the reader's OS with no script).
impl PageSource for design_live::v3::Pages {
    fn page(&self, route: &Route, notes: Rc<RefCell<Vec<String>>>) -> Element {
        design_live::v3::Pages::page(self, &route.id, notes)
    }
}

/// [`export_site`] for a format-3 app: the same loop, layout and
/// all-or-nothing swap, with `pages` (built from that app) as the source.
pub fn export_site_v3(pages: Arc<design_live::v3::Pages>, out: &Path) -> Result<ExportReport, ExportError> {
    // A format-3 route has the fields the loop reads, under the same names.
    let routes: Vec<Route> = pages
        .app()
        .routes
        .iter()
        .map(|r| Route { id: r.id.clone(), path: r.path.clone(), label: r.label.clone(), screen: r.screen.clone() })
        .collect();
    export_routes(&routes, pages, || {}, out)
}

fn export_routes(routes: &[Route], source: Arc<dyn PageSource>, install_theme: fn(), out: &Path) -> Result<ExportReport, ExportError> {
    let plain = |message: String| ExportError { route: None, node: None, path: None, message };
    if !out.is_absolute() {
        return Err(plain(format!("the output folder must be an absolute path: {}", out.display())));
    }
    let Some(name) = out.file_name() else {
        return Err(plain(format!("the output folder has no name: {}", out.display())));
    };
    let staging = out.with_file_name(format!("{}.tmp-{}", name.to_string_lossy(), std::process::id()));
    // Left by an earlier export of this process that was cut short.
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(|e| ExportError::io(&staging, e))?;
    }
    std::fs::create_dir(&staging).map_err(|e| ExportError::io(&staging, e))?;
    let written = write_pages(routes, source, install_theme, &staging);
    let report = match written {
        Ok(report) => report,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    swap_into(&staging, out)?;
    Ok(report)
}

fn write_pages(routes: &[Route], source: Arc<dyn PageSource>, install_theme: fn(), dir: &Path) -> Result<ExportReport, ExportError> {
    let start = Instant::now();
    let mut pages = Vec::with_capacity(routes.len());
    let mut notes = Vec::new();
    for route in routes {
        let page_start = Instant::now();
        let (page, page_notes) = render_page(route, source.clone(), install_theme)?;
        let document = backend_ssr::render_document_with(&page, &backend_ssr::DocumentOptions::default());
        let file = backend_ssr::export_path(dir, &route.path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ExportError::io(parent, e))?;
        }
        std::fs::write(&file, &document).map_err(|e| ExportError::io(&file, e))?;
        let rel = file.strip_prefix(dir).expect("the page is inside the folder");
        pages.push(PageReport {
            path: route.path.clone(),
            file: rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"),
            bytes: document.len() as u64,
            ms: page_start.elapsed().as_millis() as u64,
        });
        notes.extend(page_notes.into_iter().map(|n| format!("{}: {n}", route.path)));
    }
    let total_bytes = pages.iter().map(|p| p.bytes).sum();
    Ok(ExportReport { pages, total_bytes, ms: start.elapsed().as_millis() as u64, notes })
}

/// One route over SSR, on its own large-stack thread.
fn render_page(route: &Route, source: Arc<dyn PageSource>, install_theme: fn()) -> Result<(backend_ssr::RenderedPage, Vec<String>), ExportError> {
    let owned = route.clone();
    let thread_source = source.clone();
    let joined = std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let notes = Rc::new(RefCell::new(Vec::new()));
            let out = notes.clone();
            let path = owned.path.clone();
            let page = backend_ssr::newcore::render_path_with(&path, |_| {}, move || {
                install_theme();
                runtime_shared::set_page_metadata(runtime_shared::PageMetadata {
                    title: Some(owned.label.clone()),
                    ..Default::default()
                });
                thread_source.page(&owned, out)
            });
            let notes = notes.borrow().clone();
            (page, notes)
        })
        .map_err(|e| ExportError { route: Some(route.path.clone()), node: None, path: None, message: format!("spawn a render thread: {e}") })?
        .join();
    joined.map_err(|panic| {
        let message = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "the render panicked".to_string());
        // The walker's own failures name their node; a component's panic is
        // found by rendering nodes alone.
        let named = message.strip_prefix("node `").and_then(|r| r.split_once('`')).map(|(id, _)| id.to_string());
        let node = named.or_else(|| source.culprit(route));
        ExportError { route: Some(route.path.clone()), node, path: None, message }
    })
}

/// Replace `out` with the fully written `staging` folder. The old output
/// moves aside first and comes back if the new one can't take its place,
/// so `out` is always either the old site or the new one.
pub(crate) fn swap_into(staging: &Path, out: &Path) -> Result<(), ExportError> {
    let aside: Option<PathBuf> = if out.exists() {
        let name = out.file_name().expect("checked by the caller").to_string_lossy();
        let aside = out.with_file_name(format!("{name}.old-{}", std::process::id()));
        if aside.exists() {
            std::fs::remove_dir_all(&aside).map_err(|e| ExportError::io(&aside, e))?;
        }
        if let Err(e) = std::fs::rename(out, &aside) {
            let _ = std::fs::remove_dir_all(staging);
            return Err(ExportError::io(out, e));
        }
        Some(aside)
    } else {
        None
    };
    if let Err(e) = std::fs::rename(staging, out) {
        if let Some(aside) = &aside {
            let _ = std::fs::rename(aside, out);
        }
        let _ = std::fs::remove_dir_all(staging);
        return Err(ExportError::io(out, e));
    }
    if let Some(aside) = aside {
        // The new site is in place; a leftover old copy is only clutter.
        let _ = std::fs::remove_dir_all(aside);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("design-host-site-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, file: &str, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(file), body).unwrap();
    }

    #[test]
    fn swap_replaces_the_old_output_and_leaves_no_staging_or_aside() {
        let root = scratch("swap");
        let out = root.join("site");
        write(&out, "old.html", "old");
        let staging = root.join("site.tmp-1");
        write(&staging, "index.html", "new");
        swap_into(&staging, &out).unwrap();
        assert_eq!(std::fs::read_to_string(out.join("index.html")).unwrap(), "new");
        assert!(!out.join("old.html").exists(), "the old site's files are gone");
        let left: Vec<_> = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("site")]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn swap_into_a_fresh_folder() {
        let root = scratch("fresh");
        let out = root.join("site");
        let staging = root.join("site.tmp-1");
        write(&staging, "index.html", "new");
        swap_into(&staging, &out).unwrap();
        assert_eq!(std::fs::read_to_string(out.join("index.html")).unwrap(), "new");
        assert!(!staging.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_swap_puts_the_old_output_back() {
        let root = scratch("failed");
        let out = root.join("site");
        write(&out, "index.html", "old");
        // No staging folder: the rename into place fails after the old
        // output has moved aside.
        let staging = root.join("site.tmp-1");
        let err = swap_into(&staging, &out).unwrap_err();
        assert_eq!(err.path.as_deref(), Some(out.display().to_string().as_str()));
        assert_eq!(std::fs::read_to_string(out.join("index.html")).unwrap(), "old");
        let left: Vec<_> = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("site")], "the aside copy went back");
        std::fs::remove_dir_all(root).unwrap();
    }
}
