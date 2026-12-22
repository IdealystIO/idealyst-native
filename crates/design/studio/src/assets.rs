//! The Images panel: the project's images (its `assets/` folder), a drop
//! zone and an **Add image** button that upload into it, and per image its
//! path, a thumbnail, a **Copy path** button and a **Copy reference for
//! your agent** chip (website builder UC-11, UI-4).
//!
//! It sits in the sidebar under the design files, not in the stage's
//! footer: the footer is one compact row of controls that change what the
//! renders show, and a thumbnail list with a drop zone needs height and
//! scrolls. The sidebar is already the project's list of things; images
//! are more of them.
//!
//! An upload is `POST /assets?name=…` with the page's token
//! (`crates/design/mcp/src/live.rs`); the server sniffs, names and stores
//! the file and every open studio hears an `assets` event. A token from
//! before a server restart gets 403: the panel reloads the page's token
//! once and retries. Uploading only stores the image: the agent places it,
//! from the copied reference or `design_asset list`.
//!
//! Every word the panel shows is in [`AssetsLabels`], English by default.

use std::cell::RefCell;
use std::rc::Rc;

use file_picker::{FileDropZone, FilePicker, MediaKind, PickOutcome, PickRequest, PickedFile};
use idea_ui::{
    tone, Alert, Button, ButtonSize, ButtonVariant, Chip, ChipSize, ChipVariant, Image, Progress, Stack, StackAlign, StackAxis,
    StackGap, StackJustify, Typography, TypographyKind,
};
use idea_ui_layout::{Blank, ListPhase, ListStates};
use runtime_core::{component, rx, signal, stylesheet, ui, AlignItems, BorderStyle, Element, FlexDirection, Signal, StyleApplication};

use crate::bridge;
use crate::logic::{self, Asset, Uploaded};

/// The panel's words. Interpolated ones are functions, so a translation
/// controls the word order.
#[derive(Clone)]
pub struct AssetsLabels {
    /// The panel's heading.
    pub title: String,
    /// The button that opens the file picker.
    pub add: String,
    /// The drop zone at rest.
    pub drop_hint: String,
    /// The drop zone while a file is dragged over it.
    pub drop_release: String,
    /// The empty list.
    pub empty_title: String,
    pub empty_body: String,
    /// While a file uploads, from its name.
    pub uploading: Rc<dyn Fn(&str) -> String>,
    /// The failure's title, from the file's name.
    pub failed: Rc<dyn Fn(&str) -> String>,
    /// Why: the content isn't an image the project takes.
    pub not_image: String,
    /// Why: over the size limit.
    pub too_large: String,
    /// Why: the server restarted and the page's token is still refused.
    pub stale: String,
    /// An image's details, from its pixel size (when known) and byte size.
    pub details: Rc<dyn Fn(Option<&str>, &str) -> String>,
    /// A thumbnail's alternative text, from the image's file name.
    pub thumbnail_alt: Rc<dyn Fn(&str) -> String>,
    /// The button that copies an image's path.
    pub copy_path: String,
    /// The chip that copies a reference for the agent.
    pub copy_reference: String,
    /// Either, just after it copied.
    pub copied: String,
}

impl AssetsLabels {
    /// The English words.
    pub fn english() -> Self {
        AssetsLabels {
            title: "Images".into(),
            add: "Add image".into(),
            drop_hint: "Drop images here to add them to the project".into(),
            drop_release: "Release to add".into(),
            empty_title: "No images yet".into(),
            empty_body: "Drop one above or use Add image, then copy its reference for your agent.".into(),
            uploading: Rc::new(|name| format!("Adding {name}")),
            failed: Rc::new(|name| format!("{name} wasn't added")),
            not_image: "It isn't an image: use png, jpg, webp, gif, svg, avif or ico.".into(),
            too_large: "It's over 20 MB.".into(),
            stale: "The preview server restarted. Reload the page and try again.".into(),
            details: Rc::new(|size, bytes| match size {
                Some(size) => format!("{size} · {bytes}"),
                None => bytes.to_owned(),
            }),
            thumbnail_alt: Rc::new(|name| name.to_owned()),
            copy_path: "Copy path".into(),
            copy_reference: "Copy reference for your agent".into(),
            copied: "Copied".into(),
        }
    }
}

impl Default for AssetsLabels {
    fn default() -> Self {
        Self::english()
    }
}

impl PartialEq for AssetsLabels {
    /// Labels are set once for the page; a panel never rebuilds for them.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Why an upload failed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Why {
    NotImage,
    TooLarge,
    Stale,
    /// The server's or the browser's own reason.
    Other(String),
}

/// Where the latest upload stands.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Upload {
    Idle,
    /// Sending `name`, `share` of it sent (0 to 1).
    Sending { name: String, share: f32 },
    Failed { name: String, why: Why },
}

/// The panel's state: page-lifetime signals, so an upload finishing after
/// the sidebar was hidden (narrow window) still has somewhere to land.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Images {
    pub(crate) list: Signal<Vec<Asset>>,
    pub(crate) listed: Signal<bool>,
    pub(crate) upload: Signal<Upload>,
    /// The copy control that copied last (`path:` or `ref:` plus the path).
    pub(crate) copied: Signal<String>,
}

std::thread_local! {
    /// A token fetched after a 403, newer than the one in the page's HTML.
    static TOKEN: RefCell<Option<String>> = const { RefCell::new(None) };
}

impl Images {
    pub(crate) fn new() -> Self {
        Images { list: signal(Vec::new()), listed: signal(false), upload: signal(Upload::Idle), copied: signal(String::new()) }
    }

    /// An `assets` event from the project stream: the list as it is now.
    pub(crate) fn on_event(self, data: &str) {
        if let Some(list) = logic::assets(data) {
            self.list.set(list);
            self.listed.set(true);
        }
    }

    fn set(self, upload: Upload) {
        self.upload.set(upload);
        runtime_shared::host::request_flush();
    }

    /// Upload `files` one after another.
    async fn send(self, files: Vec<PickedFile>) {
        for file in files {
            let name = file.name().to_owned();
            if file.size().is_some_and(|n| n > logic::MAX_UPLOAD_BYTES) {
                self.set(Upload::Failed { name, why: Why::TooLarge });
                continue;
            }
            self.set(Upload::Sending { name: name.clone(), share: 0.0 });
            let bytes = match file.read_all().await {
                Ok(bytes) => bytes,
                Err(e) => {
                    self.set(Upload::Failed { name, why: Why::Other(e.to_string()) });
                    continue;
                }
            };
            let mut answer = self.post(&name, &bytes, token()).await;
            if answer == Uploaded::StaleToken {
                if let Some(fresh) = bridge::get_text("/").await.ok().and_then(|page| logic::token_in_page(&page)) {
                    TOKEN.with(|t| *t.borrow_mut() = Some(fresh.clone()));
                    answer = self.post(&name, &bytes, fresh).await;
                }
            }
            match answer {
                Uploaded::Stored(asset) => {
                    // Shown now; the server's event confirms it shortly.
                    let mut list = self.list.peek();
                    if !list.iter().any(|a| a.path == asset.path) {
                        list.push(asset);
                        list.sort_by(|a, b| a.path.cmp(&b.path));
                        self.list.set(list);
                    }
                    self.listed.set(true);
                    self.set(Upload::Idle);
                }
                Uploaded::StaleToken => self.set(Upload::Failed { name, why: Why::Stale }),
                Uploaded::NotImage => self.set(Upload::Failed { name, why: Why::NotImage }),
                Uploaded::TooLarge => self.set(Upload::Failed { name, why: Why::TooLarge }),
                Uploaded::Failed(reason) => self.set(Upload::Failed { name, why: Why::Other(reason) }),
            }
        }
    }

    async fn post(self, name: &str, bytes: &[u8], token: String) -> Uploaded {
        let shown = name.to_owned();
        let (status, body) = bridge::upload(&logic::upload_url(name), &token, bytes, move |share| {
            self.set(Upload::Sending { name: shown.clone(), share });
        })
        .await;
        Uploaded::read(status, &body)
    }

    /// Open the file picker (images, several at once) and upload the picks.
    fn pick(self) {
        runtime_core::driver::spawn_detached(async move {
            if let Ok(PickOutcome::Picked(files)) = FilePicker::new().pick(PickRequest::media(MediaKind::Images).multiple()).await {
                self.send(files).await;
            }
        });
    }

    /// Copy `text`, marking the control `key` as just copied.
    fn copy(self, key: String, text: String) {
        runtime_core::driver::spawn_detached(async move {
            if clipboard::set_text(&text).await.is_ok() {
                self.copied.set(key);
                runtime_shared::host::request_flush();
            }
        });
    }
}

/// The token uploads send: the newest fetched, else the page's.
fn token() -> String {
    TOKEN.with(|t| t.borrow().clone()).unwrap_or_else(bridge::token)
}

/// A thumbnail's side, in CSS pixels: big enough to tell photos apart in
/// a sidebar, small enough to keep a row to its text's height.
const THUMBNAIL: f32 = 48.0;

/// The Images panel.
#[component]
pub(crate) fn AssetsPanel(#[prop(required, static)] images: Images, #[prop(static)] labels: AssetsLabels) -> Element {
    let zone = FileDropZone::new().on_drop(move |files| runtime_core::driver::spawn_detached(images.send(files)));
    let active = zone.active();
    let hint = {
        let (rest, release) = (labels.drop_hint.clone(), labels.drop_release.clone());
        rx!(if active.get() { release.clone() } else { rest.clone() })
    };
    let add: Rc<dyn Fn()> = Rc::new(move || images.pick());
    let list = images.list;
    let blank = Blank::new(labels.empty_title.clone()).body(labels.empty_body.clone());
    let row_labels = labels.clone();
    ui! {
        Stack(gap = StackGap::Sm) {
            Stack(axis = StackAxis::Row, align = StackAlign::Center, justify = StackJustify::Between) {
                Typography(content = labels.title.clone(), kind = TypographyKind::Overline, muted = true)
                Button(label = labels.add.clone(), on_click = add, size = ButtonSize::Sm, variant = ButtonVariant::Soft, test_id = Some("studio-assets-add"))
            }
            view(
                style = move || if active.get() { StyleApplication::new(DropActive::sheet()) } else { StyleApplication::new(DropIdle::sheet()) },
                test_id = "studio-assets-drop",
            ) {
                Typography(content = hint.clone(), kind = TypographyKind::Caption, muted = true)
            }
            .on_file_drop(zone.handler())
            UploadStatus(images = images, labels = labels.clone())
            ListStates(
                phase = rx!(if images.listed.get() { ListPhase::Ready } else { ListPhase::Loading }),
                is_empty = rx!(list.get().is_empty()),
                blank = blank,
                rows = move || {
                    let labels = row_labels.clone();
                    ui! {
                        Stack(gap = StackGap::Sm) {
                            for asset in list, key = asset.path.clone() {
                                AssetRow(images = images, asset = asset.clone(), labels = labels.clone())
                            }
                        }
                    }
                },
            )
        }
    }
}

/// The latest upload: its progress, or why it failed.
#[component]
fn UploadStatus(#[prop(required, static)] images: Images, #[prop(static)] labels: AssetsLabels) -> Element {
    ui! {
        match images.upload.get() {
            Upload::Idle => {}
            Upload::Sending { name, share } => {
                Stack(gap = StackGap::Xs) {
                    Typography(content = (labels.uploading)(name), kind = TypographyKind::Caption, muted = true)
                    Progress(value = *share)
                }
            }
            Upload::Failed { name, why } => {
                Alert(
                    title = (labels.failed)(name),
                    body = Some(match why {
                        Why::NotImage => labels.not_image.clone(),
                        Why::TooLarge => labels.too_large.clone(),
                        Why::Stale => labels.stale.clone(),
                        Why::Other(reason) => reason.clone(),
                    }),
                    tone = tone::Danger,
                    test_id = Some("studio-assets-failed"),
                )
            }
        }
    }
}

/// One image: thumbnail, path, size, and the two copy controls.
#[component]
fn AssetRow(#[prop(required, static)] images: Images, #[prop(required, static)] asset: Asset, #[prop(static)] labels: AssetsLabels) -> Element {
    let name = logic::asset_name(&asset).to_owned();
    let size = logic::pixel_size(&asset);
    let details = (labels.details)(size.as_deref(), &logic::byte_size(asset.bytes));
    let path_key = format!("path:{}", asset.path);
    let reference_key = format!("ref:{}", asset.path);
    let copy_path: Rc<dyn Fn()> = {
        let (key, text) = (path_key.clone(), asset.path.clone());
        Rc::new(move || images.copy(key.clone(), text.clone()))
    };
    let copy_reference: Rc<dyn Fn()> = {
        let (key, text) = (reference_key.clone(), logic::reference(&asset));
        Rc::new(move || images.copy(key.clone(), text.clone()))
    };
    let copied = images.copied;
    let path_label = {
        let (idle, done) = (labels.copy_path.clone(), labels.copied.clone());
        rx!(if copied.get() == path_key { done.clone() } else { idle.clone() })
    };
    let reference_label = {
        let (idle, done) = (labels.copy_reference.clone(), labels.copied.clone());
        rx!(if copied.get() == reference_key { done.clone() } else { idle.clone() })
    };
    ui! {
        view(style = AssetRowStyle()) {
            Image(src = asset.path.clone(), alt = Some((labels.thumbnail_alt)(&name)), width = Some(THUMBNAIL), height = Some(THUMBNAIL))
            Stack(gap = StackGap::Xs) {
                Typography(content = asset.path.clone(), kind = TypographyKind::BodySm)
                Typography(content = details.clone(), kind = TypographyKind::Caption, muted = true)
                Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center, wrap = true) {
                    Button(label = path_label.clone(), on_click = copy_path.clone(), size = ButtonSize::Sm, variant = ButtonVariant::Ghost)
                    Chip(label = reference_label.clone(), on_select = Some(copy_reference.clone()), size = ChipSize::Sm, variant = ChipVariant::Outlined)
                }
            }
        }
    }
}

stylesheet! {
    /// The drop zone at rest: a dashed outline the hint sits in.
    DropIdle<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            padding: t.spacing.md(),
            border_width: 1.0,
            border_style: BorderStyle::Dashed,
            border_color: t.color.border(),
            border_radius: t.radius.md(),
        }
    }
}

stylesheet! {
    /// The drop zone while a file is dragged over it: the outline in the
    /// focus colour, as a focused control's.
    DropActive<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            padding: t.spacing.md(),
            border_width: 1.0,
            border_style: BorderStyle::Dashed,
            border_color: t.color.focus_ring(),
            border_radius: t.radius.md(),
        }
    }
}

stylesheet! {
    /// An image's row: the thumbnail beside its text.
    AssetRowStyle<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::FlexStart,
            gap: t.spacing.sm(),
        }
    }
}
