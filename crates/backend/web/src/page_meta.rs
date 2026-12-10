//! `AppEnvOps::set_page_metadata` for the browser: `document.title` plus
//! the same `<head>` tags `backend-ssr`'s `render_document` writes
//! (`description`, `og:title`, `og:description`, `og:image`,
//! `rel=canonical`), so a server-rendered page and a page reached by
//! navigating in the browser carry identical metadata.
//!
//! A field the app leaves unset gets the document's own value back: the
//! value the served HTML had when this module first touched that tag
//! (`index.html`'s `<title>`, or the first server-rendered page's), or no
//! tag at all if the served HTML had none. Without the restore, moving
//! from a screen that sets a description to one that doesn't would keep
//! the old screen's description.

use std::cell::RefCell;
use std::collections::HashMap;

use runtime_shared::PageMetadata;
use web_glue::dom::Document;

/// One managed `<head>` tag: how to find it, how to make it, which
/// attribute carries the value.
struct Tag {
    selector: &'static str,
    element: &'static str,
    /// The identifying attribute set on a tag this module creates.
    key: (&'static str, &'static str),
    value_attr: &'static str,
}

const DESCRIPTION: Tag = Tag {
    selector: r#"meta[name="description"]"#,
    element: "meta",
    key: ("name", "description"),
    value_attr: "content",
};
const OG_TITLE: Tag = Tag {
    selector: r#"meta[property="og:title"]"#,
    element: "meta",
    key: ("property", "og:title"),
    value_attr: "content",
};
const OG_DESCRIPTION: Tag = Tag {
    selector: r#"meta[property="og:description"]"#,
    element: "meta",
    key: ("property", "og:description"),
    value_attr: "content",
};
const OG_IMAGE: Tag = Tag {
    selector: r#"meta[property="og:image"]"#,
    element: "meta",
    key: ("property", "og:image"),
    value_attr: "content",
};
const CANONICAL: Tag = Tag {
    selector: r#"link[rel="canonical"]"#,
    element: "link",
    key: ("rel", "canonical"),
    value_attr: "href",
};

thread_local! {
    /// The served document's own values, captured on first touch:
    /// `None` = the tag was absent. Keyed by selector; `"title"` for
    /// `document.title`.
    static ORIGINAL: RefCell<HashMap<&'static str, Option<String>>> =
        RefCell::new(HashMap::new());
}

fn original(key: &'static str, read: impl FnOnce() -> Option<String>) -> Option<String> {
    ORIGINAL.with(|o| o.borrow_mut().entry(key).or_insert_with(read).clone())
}

/// Bring the document in line with `meta`.
pub(crate) fn apply(doc: &Document, meta: &PageMetadata) {
    let title_orig = original("title", || Some(doc.title()));
    let title = meta.title.clone().or(title_orig).unwrap_or_default();
    if doc.title() != title {
        doc.set_title(&title);
    }
    set_tag(doc, &DESCRIPTION, meta.description.as_deref());
    set_tag(doc, &OG_TITLE, meta.title.as_deref());
    set_tag(doc, &OG_DESCRIPTION, meta.description.as_deref());
    set_tag(doc, &OG_IMAGE, meta.og_image.as_deref());
    set_tag(doc, &CANONICAL, meta.canonical_url.as_deref());
}

fn set_tag(doc: &Document, tag: &Tag, value: Option<&str>) {
    let existing = doc.query_selector(tag.selector).ok().flatten();
    let orig = original(tag.selector, || {
        existing.as_ref().and_then(|e| e.get_attribute(tag.value_attr))
    });
    let want = value.map(str::to_owned).or(orig);
    match (want, existing) {
        (Some(v), Some(el)) => {
            if el.get_attribute(tag.value_attr).as_deref() != Some(v.as_str()) {
                let _ = el.set_attribute(tag.value_attr, &v);
            }
        }
        (Some(v), None) => {
            let Ok(el) = doc.create_element(tag.element) else {
                return;
            };
            let _ = el.set_attribute(tag.key.0, tag.key.1);
            let _ = el.set_attribute(tag.value_attr, &v);
            if let Some(head) = doc.head() {
                let _ = head.append_child(&el);
            }
        }
        (None, Some(el)) => el.remove(),
        (None, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    fn doc() -> Document {
        web_glue::dom::window().unwrap().document().unwrap()
    }

    fn content(sel: &str, attr: &str) -> Option<String> {
        doc().query_selector(sel).ok().flatten().and_then(|e| e.get_attribute(attr))
    }

    /// One test, in order: the originals are captured once per page.
    #[wasm_bindgen_test]
    fn regression_navigation_updates_title_and_head_tags_then_restores() {
        let d = doc();
        d.set_title("Served title");

        apply(&d, &PageMetadata {
            title: Some("Platforms".into()),
            description: Some("How one app runs".into()),
            og_image: Some("/og.png".into()),
            canonical_url: Some("https://idealyst.io/platforms".into()),
        });
        assert_eq!(d.title(), "Platforms");
        assert_eq!(content(r#"meta[name="description"]"#, "content").as_deref(), Some("How one app runs"));
        assert_eq!(content(r#"meta[property="og:title"]"#, "content").as_deref(), Some("Platforms"));
        assert_eq!(content(r#"meta[property="og:image"]"#, "content").as_deref(), Some("/og.png"));
        assert_eq!(
            content(r#"link[rel="canonical"]"#, "href").as_deref(),
            Some("https://idealyst.io/platforms")
        );

        // The next screen sets only a title.
        apply(&d, &PageMetadata { title: Some("Philosophy".into()), ..Default::default() });
        assert_eq!(d.title(), "Philosophy");
        assert_eq!(content(r#"meta[name="description"]"#, "content"), None, "description not carried over");
        assert_eq!(content(r#"meta[property="og:image"]"#, "content"), None);

        // Nothing set: the served document's own title comes back.
        apply(&d, &PageMetadata::default());
        assert_eq!(d.title(), "Served title");
    }
}
