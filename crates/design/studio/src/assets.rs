//! The Images panel (spec 3868 UI-12), the file side's other tab: the
//! project's images (its `assets/` folder), newest first, a drop zone and an
//! **Add image** button that upload into it, and per image its name, size,
//! the designs that use it, **Copy for your agent** and a **Copy path**
//! button. Files dropped anywhere on the studio are added too
//! ([`Images::drop_zone`]).
//!
//! An upload is `POST /assets?name=…` with the page's token
//! (`crates/design/mcp/src/live.rs`); the server sniffs, names and stores
//! the file and every open studio hears an `assets` event. A token from
//! before a server restart gets 403: the panel reloads the page's token
//! once and retries. Files upload one at a time, however they arrived, and
//! each refusal stays on screen until dismissed. Uploading only stores the
//! image: the agent places it.
//!
//! Every word the panel shows is in [`AssetsLabels`], English by default.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use file_picker::{FileDropZone, FilePicker, MediaKind, PickOutcome, PickRequest, PickedFile};
use icons_lucide::{CHECK, IMAGE_OFF, LINK, PLUS};
use idea_ui::{
    tone, Alert, AlertClose, Button, ButtonSize, ButtonVariant, Field, FieldSize, Icon, IconButton, IconButtonSize, IconButtonVariant,
    Image, Menu, MenuItem, Progress, Stack, StackAlign, StackAxis, StackGap, StackJustify, Typography, TypographyKind,
    MONO_FONT_STACK,
};
use idea_ui_layout::{Blank, ListPhase, ListStates};
use runtime_core::{
    component, effect, memo, rx, signal, stylesheet, ui, AlignItems, AnchorTarget, BorderStyle, Element, FlexDirection, FontFamily,
    IconData, JustifyContent, Length, Overflow, PressableHandle, Reactive, Ref, Signal, StyleApplication,
};

use crate::bridge;
use crate::copy::{copy_then, CopyForAgent};
use crate::labels::DesignLabels;
use crate::logic::{self, Asset, Uploaded};
use crate::shell::{Form, Studio};
use crate::theme_page::OnChecker;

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
    /// The drop zone while a file is dragged over the studio.
    pub drop_release: String,
    /// The empty list.
    pub empty_title: String,
    pub empty_body: String,
    /// While files upload: the current one's name, its place and how many
    /// there are.
    pub uploading: Rc<dyn Fn(&str, usize, usize) -> String>,
    /// A refusal's title, from the file's name.
    pub failed: Rc<dyn Fn(&str) -> String>,
    /// Why: the content isn't an image the project takes.
    pub not_image: String,
    /// Why: over the size limit.
    pub too_large: String,
    /// Why: the name can't be used.
    pub bad_name: String,
    /// Why: the server restarted and the page's token is still refused.
    pub stale: String,
    /// Why: the server didn't answer.
    pub no_answer: String,
    /// The close button of a refusal.
    pub dismiss: String,
    /// An image's details, from its pixel size (when known) and byte size.
    pub details: Rc<dyn Fn(Option<&str>, &str) -> String>,
    /// A thumbnail's alternative text, from the image's file name.
    pub thumbnail_alt: Rc<dyn Fn(&str) -> String>,
    /// The image-off icon's text, when a thumbnail won't load.
    pub broken: String,
    /// The button that copies an image's path, and its tooltip.
    pub copy_path: String,
    /// The button that copies a reference for the agent.
    pub copy_reference: String,
    /// Either, just after it copied.
    pub copied: String,
    /// The filter's placeholder, over twenty images.
    pub find: String,
    /// The one design that uses an image.
    pub used_by_one: Rc<dyn Fn(&str) -> String>,
    /// How many designs use an image.
    pub used_by_many: Rc<dyn Fn(usize) -> String>,
    pub unused: String,
}

impl AssetsLabels {
    /// The English words.
    pub fn english() -> Self {
        AssetsLabels {
            title: "assets/".into(),
            add: "Add image".into(),
            drop_hint: "Drop images here".into(),
            drop_release: "Release to add".into(),
            empty_title: "No images yet".into(),
            empty_body: "Drop one above or add it, then copy it for your agent to place.".into(),
            uploading: Rc::new(|name, at, total| format!("Adding {name} · {at} of {total}")),
            failed: Rc::new(|name| format!("{name} wasn't added")),
            not_image: "It isn't an image. Use png, jpg, webp, gif, svg, avif or ico.".into(),
            too_large: "It's over 20 MB.".into(),
            bad_name: "Its name can't be used. Rename it and try again.".into(),
            stale: "This page is out of date. Reload it and try again.".into(),
            no_answer: "The preview server didn't answer. Try again when it's back.".into(),
            dismiss: "Dismiss".into(),
            details: Rc::new(|size, bytes| match size {
                Some(size) => format!("{size} · {bytes}"),
                None => bytes.to_owned(),
            }),
            thumbnail_alt: Rc::new(|name| name.to_owned()),
            broken: "Image can't be shown".into(),
            copy_path: "Copy path".into(),
            copy_reference: "Copy for your agent".into(),
            copied: "Copied".into(),
            find: "Find an image".into(),
            used_by_one: Rc::new(|name| format!("Used by {name}")),
            used_by_many: Rc::new(|n| format!("Used by {n} designs")),
            unused: "Not used yet".into(),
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
    BadName,
    Stale,
    NoAnswer,
    /// The server's or the browser's own reason.
    Other(String),
}

/// A file that wasn't added.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Refused {
    /// Its row's key.
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) why: Why,
}

/// Where the uploads stand.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Upload {
    Idle,
    /// Sending `name`, `share` of it sent (0 to 1): the `at`th of `total`.
    Sending { name: String, share: f32, at: usize, total: usize },
}

/// The panel's state: page-lifetime signals, so an upload finishing after
/// the sidebar was hidden (narrow window) still has somewhere to land.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Images {
    pub(crate) list: Signal<Vec<Asset>>,
    pub(crate) listed: Signal<bool>,
    pub(crate) upload: Signal<Upload>,
    pub(crate) refused: Signal<Vec<Refused>>,
    /// The path whose **Copy path** just copied, `""` for none.
    pub(crate) copied: Signal<String>,
    /// A file is being dragged over the studio.
    pub(crate) dragging: Signal<bool>,
    pub(crate) filter: Signal<String>,
}

std::thread_local! {
    /// A token fetched after a 403, newer than the one in the page's HTML.
    static TOKEN: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The files waiting to upload, and how many of this run are done.
    static QUEUE: RefCell<VecDeque<PickedFile>> = const { RefCell::new(VecDeque::new()) };
    static RUNNING: Cell<bool> = const { Cell::new(false) };
    static NEXT_REFUSAL: Cell<u64> = const { Cell::new(0) };
}

impl Images {
    pub(crate) fn new() -> Self {
        Images {
            list: signal(Vec::new()),
            listed: signal(false),
            upload: signal(Upload::Idle),
            refused: signal(Vec::new()),
            copied: signal(String::new()),
            dragging: signal(false),
            filter: signal(String::new()),
        }
    }

    /// An `assets` event from the project stream: the list as it is now.
    pub(crate) fn on_event(self, data: &str) {
        if let Some(list) = logic::assets(data) {
            self.list.set(logic::newest_first(list));
            self.listed.set(true);
        }
    }

    /// The studio's drop target: files dropped anywhere are uploaded, after
    /// `opened` shows the panel. Call it from a component body.
    pub(crate) fn drop_zone(self, opened: impl Fn() + 'static) -> FileDropZone {
        FileDropZone::new()
            .on_enter(move || self.dragging.set(true))
            .on_leave(move || self.dragging.set(false))
            .on_drop(move |files| {
                self.dragging.set(false);
                opened();
                runtime_core::driver::spawn_detached(self.send(files));
            })
    }

    fn set(self, upload: Upload) {
        self.upload.set(upload);
        runtime_shared::host::request_flush();
    }

    pub(crate) fn refuse(self, name: String, why: Why) {
        let id = NEXT_REFUSAL.with(|n| n.replace(n.get() + 1));
        self.refused.update(|list| {
            let mut list = list.clone();
            list.push(Refused { id, name: name.clone(), why: why.clone() });
            list
        });
        runtime_shared::host::request_flush();
    }

    /// Queue `files` and upload the queue one at a time, unless an upload is
    /// already running it.
    async fn send(self, files: Vec<PickedFile>) {
        QUEUE.with(|q| q.borrow_mut().extend(files));
        if RUNNING.with(|r| r.replace(true)) {
            return;
        }
        let mut done = 0;
        while let Some(file) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
            done += 1;
            self.send_one(file, done).await;
        }
        RUNNING.with(|r| r.set(false));
        self.set(Upload::Idle);
    }

    async fn send_one(self, file: PickedFile, at: usize) {
        let name = file.name().to_owned();
        if file.size().is_some_and(|n| n > logic::MAX_UPLOAD_BYTES) {
            return self.refuse(name, Why::TooLarge);
        }
        self.sending(&name, 0.0, at);
        let bytes = match file.read_all().await {
            Ok(bytes) => bytes,
            Err(e) => return self.refuse(name, Why::Other(e.to_string())),
        };
        let mut answer = self.post(&name, &bytes, token(), at).await;
        if answer == Uploaded::StaleToken {
            if let Some(fresh) = fresh_token().await {
                answer = self.post(&name, &bytes, fresh, at).await;
            }
        }
        match answer {
            Uploaded::Stored(asset) => self.stored(asset),
            Uploaded::StaleToken => self.refuse(name, Why::Stale),
            Uploaded::NotImage => self.refuse(name, Why::NotImage),
            Uploaded::TooLarge => self.refuse(name, Why::TooLarge),
            Uploaded::BadName => self.refuse(name, Why::BadName),
            Uploaded::NoAnswer => self.refuse(name, Why::NoAnswer),
            Uploaded::Failed(reason) => self.refuse(name, Why::Other(reason)),
        }
    }

    /// Show a stored image first now; the server's event confirms it shortly.
    pub(crate) fn stored(self, mut asset: Asset) {
        let mut list = self.list.peek();
        let newest = list.iter().filter_map(|a| a.modified).max().unwrap_or(0);
        asset.modified = asset.modified.or(Some(newest + 1));
        list.retain(|a| a.path != asset.path);
        list.push(asset);
        self.list.set(logic::newest_first(list));
        self.listed.set(true);
        runtime_shared::host::request_flush();
    }

    fn sending(self, name: &str, share: f32, at: usize) {
        let total = at + QUEUE.with(|q| q.borrow().len());
        self.set(Upload::Sending { name: name.to_owned(), share, at, total });
    }

    async fn post(self, name: &str, bytes: &[u8], token: String, at: usize) -> Uploaded {
        let shown = name.to_owned();
        let (status, body) = bridge::upload(&logic::upload_url(name), &token, bytes, move |share| self.sending(&shown, share, at)).await;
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
}

/// The token uploads send: the newest fetched, else the page's.
fn token() -> String {
    TOKEN.with(|t| t.borrow().clone()).unwrap_or_else(bridge::token)
}

/// The token of the server that answers now: it differs from this page's once
/// the server restarted.
async fn fresh_token() -> Option<String> {
    let fresh = logic::token_in_page(&bridge::get_text("/").await.ok()?)?;
    TOKEN.with(|t| *t.borrow_mut() = Some(fresh.clone()));
    Some(fresh)
}

/// POST nothing to `url` as this page; the answer's status and body.
pub(crate) async fn post(url: &str) -> (u16, String) {
    const REFUSED: u16 = 403;
    let answer = bridge::upload(url, &token(), &[], |_| {}).await;
    if answer.0 != REFUSED {
        return answer;
    }
    match fresh_token().await {
        Some(fresh) => bridge::upload(url, &fresh, &[], |_| {}).await,
        None => answer,
    }
}

/// A thumbnail's side, in CSS pixels: big enough to tell photos apart in
/// a sidebar, small enough to keep a row to its text's height.
const THUMBNAIL: f32 = 48.0;
/// The drop zone's height at rest, and while a file is dragged over the
/// studio.
const DROP_HEIGHT: f32 = 64.0;
const DRAG_HEIGHT: f32 = 220.0;
/// Over this many images, the panel offers a filter.
const MANY_IMAGES: usize = 20;
/// How long **Copy path** says it copied.
const COPIED_MS: i32 = 2000;

/// The Images panel.
#[component]
pub(crate) fn AssetsPanel(#[prop(required, static)] s: Studio) -> Element {
    let images = s.images;
    let labels = s.labels.get().assets;
    let add: Rc<dyn Fn()> = Rc::new(move || images.pick());
    let list = images.list;
    let phone = s.form() == Form::Phone;
    let blank = Blank::new(labels.empty_title.clone()).body(labels.empty_body.clone());
    let shown = memo(move || logic::matching(&list.get(), &images.filter.get()));
    let change: Rc<dyn Fn(String)> = Rc::new(move |text: String| images.filter.set(text));
    let find = labels.find.clone();
    let row_labels = labels.clone();
    ui! {
        Stack(gap = StackGap::Sm) {
            Stack(axis = StackAxis::Row, align = StackAlign::Center, justify = StackJustify::Between) {
                if !phone {
                    Typography(content = labels.title.clone(), kind = TypographyKind::Overline, muted = true, font = Some(FontFamily::System(MONO_FONT_STACK.into())))
                }
                Button(label = labels.add.clone(), on_click = add.clone(), size = ButtonSize::Sm, variant = ButtonVariant::Soft, leading_icon = Some(PLUS), block = phone, test_id = Some("studio-assets-add"))
            }
            if !phone {
                DropZone(images = images, labels = labels.clone())
            }
            UploadStatus(images = images, labels = labels.clone())
            if list.get().len() > MANY_IMAGES {
                Field(value = images.filter, on_change = change.clone(), placeholder = Some(find.clone()), accessibility_label = Some(find.clone()), size = FieldSize::Sm, test_id = Some("studio-assets-find"))
            }
            ListStates(
                phase = rx!(if images.listed.get() { ListPhase::Ready } else { ListPhase::Loading }),
                is_empty = rx!(shown.get().is_empty()),
                blank = blank,
                rows = move || {
                    let labels = row_labels.clone();
                    ui! {
                        Stack(gap = StackGap::Md) {
                            for asset in shown, key = format!("{}|{:?}|{}", asset.path, asset.modified, asset.references.len()) {
                                AssetRow(s = s, asset = asset.clone(), labels = labels.clone())
                            }
                        }
                    }
                },
            )
        }
    }
}

/// The drop zone: a hint, grown while a file is dragged over the studio.
#[component]
fn DropZone(#[prop(required, static)] images: Images, #[prop(static)] labels: AssetsLabels) -> Element {
    let active = images.dragging;
    let hint = {
        let (rest, release) = (labels.drop_hint.clone(), labels.drop_release.clone());
        rx!(if active.get() { release.clone() } else { rest.clone() })
    };
    ui! {
        view(
            style = move || if active.get() { StyleApplication::new(DropActive::sheet()) } else { StyleApplication::new(DropIdle::sheet()) },
            test_id = "studio-assets-drop",
        ) {
            Typography(content = hint.clone(), kind = TypographyKind::Caption, muted = true)
        }
    }
}

/// The upload in progress, and each refusal until dismissed.
#[component]
fn UploadStatus(#[prop(required, static)] images: Images, #[prop(static)] labels: AssetsLabels) -> Element {
    let status_labels = labels.clone();
    ui! {
        Stack(gap = StackGap::Xs) {
            match images.upload.get() {
                Upload::Idle => {}
                Upload::Sending { name, share, at, total } => {
                    Stack(gap = StackGap::Xs) {
                        Typography(content = (status_labels.uploading)(name, *at, *total), kind = TypographyKind::Caption, muted = true)
                        Progress(value = *share)
                    }
                }
            }
            for refused in images.refused, key = refused.id {
                RefusedAlert(images = images, refused = refused.clone(), labels = labels.clone())
            }
        }
    }
}

#[component]
fn RefusedAlert(#[prop(required, static)] images: Images, #[prop(required, static)] refused: Refused, #[prop(static)] labels: AssetsLabels) -> Element {
    let id = refused.id;
    let close = AlertClose::Custom(ui! {
        IconButton(
            icon = Some(icons_lucide::X),
            label = Some(labels.dismiss.clone()),
            tooltip = Some(labels.dismiss.clone()),
            variant = IconButtonVariant::Ghost,
            size = IconButtonSize::Sm,
            on_click = Rc::new(move || images.refused.update(|list| list.iter().filter(|r| r.id != id).cloned().collect())) as Rc<dyn Fn()>,
        )
    });
    let body = match refused.why {
        Why::NotImage => labels.not_image.clone(),
        Why::TooLarge => labels.too_large.clone(),
        Why::BadName => labels.bad_name.clone(),
        Why::Stale => labels.stale.clone(),
        Why::NoAnswer => labels.no_answer.clone(),
        Why::Other(reason) => reason,
    };
    ui! {
        Alert(title = (labels.failed)(&refused.name), body = Some(body), tone = tone::Danger, close = close, test_id = Some("studio-assets-failed"))
    }
}

/// One image: thumbnail, name, size, who uses it and the two copy controls.
#[component]
fn AssetRow(#[prop(required, static)] s: Studio, #[prop(required, static)] asset: Asset, #[prop(static)] labels: AssetsLabels) -> Element {
    let images = s.images;
    let name = logic::asset_name(&asset).to_owned();
    let size = logic::pixel_size(&asset);
    let details = (labels.details)(size.as_deref(), &logic::byte_size(asset.bytes));
    let alt = (labels.thumbnail_alt)(&name);
    let reference = logic::reference(&asset);
    let copied_text: Rc<dyn Fn() -> String> = Rc::new(move || reference.clone());
    let button_labels = DesignLabels { copy: labels.copy_reference.clone(), copied: labels.copied.clone(), ..s.labels.get() };
    ui! {
        Stack(gap = StackGap::Xs) {
            view(style = AssetRowStyle()) {
                Thumbnail(src = asset.path.clone(), alt = alt, broken = labels.broken.clone())
                view(style = AssetText()) {
                    Typography(content = name.clone(), kind = TypographyKind::BodySm, font = Some(FontFamily::System(MONO_FONT_STACK.into())))
                    Typography(content = details.clone(), kind = TypographyKind::Caption, muted = true)
                    UsedBy(s = s, asset = asset.clone(), labels = labels.clone())
                }
            }
            // Under the whole row: beside the thumbnail they wrap.
            Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center, wrap = true) {
                CopyForAgent(text = copied_text, labels = button_labels.clone())
                CopyPath(images = images, path = asset.path.clone(), labels = labels.clone())
            }
        }
    }
}

/// The image on a checkerboard, or the image-off icon when it won't load.
#[component]
fn Thumbnail(#[prop(required, static)] src: String, #[prop(required, static)] alt: String, #[prop(static)] broken: String) -> Element {
    let failed = signal(false);
    let on_error: Rc<dyn Fn()> = Rc::new(move || {
        failed.set(true);
        runtime_shared::host::request_flush();
    });
    ui! {
        view(style = ThumbnailSeat()) {
            if failed.get() {
                view(test_id = "studio-asset-broken") {
                    Icon(data = IMAGE_OFF, size = 20.0)
                }.a11y_label(broken.clone())
            } else {
                OnChecker(width = THUMBNAIL, height = THUMBNAIL) {
                    Image(src = src.clone(), alt = Some(alt.clone()), width = Some(THUMBNAIL), height = Some(THUMBNAIL), on_error = Some(on_error.clone()))
                }
            }
        }
    }
}

/// "Used by Home" opens Home; with several, a menu lists them.
#[component]
fn UsedBy(#[prop(required, static)] s: Studio, #[prop(required, static)] asset: Asset, #[prop(static)] labels: AssetsLabels) -> Element {
    let users = memo(move || logic::used_by(&asset, &s.models.get()));
    ui! {
        match users.get() {
            list => { Users(s = s, users = list.clone(), labels = labels.clone()) }
        }
    }
}

/// The line for these users of an image, each a design's (path, name).
#[component]
fn Users(#[prop(required, static)] s: Studio, #[prop(required, static)] users: Vec<(String, String)>, #[prop(static)] labels: AssetsLabels) -> Element {
    let open = signal(false);
    let trigger: Ref<PressableHandle> = Ref::new();
    let toggle: Rc<dyn Fn()> = Rc::new(move || open.update(|o| !o));
    match users.as_slice() {
        [] => ui! { Typography(content = labels.unused.clone(), kind = TypographyKind::Caption, muted = true) },
        [(path, name)] => {
            let press = open_design(s, path.clone());
            let text = (labels.used_by_one)(name);
            ui! { Button(label = text, on_click = press, size = ButtonSize::Sm, variant = ButtonVariant::Ghost) }
        }
        several => {
            let text = (labels.used_by_many)(several.len());
            let several = several.to_vec();
            ui! {
                Stack(gap = StackGap::Sm) {
                    Button(label = text, on_click = toggle, size = ButtonSize::Sm, variant = ButtonVariant::Ghost, bind_to = Some(trigger))
                    if open.get() {
                        UsersMenu(s = s, users = several.clone(), open = open, trigger = trigger)
                    }
                }
            }
        }
    }
}

#[component]
fn UsersMenu(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] users: Vec<(String, String)>,
    #[prop(required, static)] open: Signal<bool>,
    #[prop(required, static)] trigger: Ref<PressableHandle>,
) -> Element {
    let dismiss: Rc<dyn Fn()> = Rc::new(move || open.set(false));
    ui! {
        Menu(target = Some(AnchorTarget::from(trigger)), on_dismiss = Some(dismiss)) {
            for user in users, key = user.0.clone() {
                MenuItem(label = user.1.clone(), on_select = open_design(s, user.0.clone()))
            }
        }
    }
}

fn open_design(s: Studio, path: String) -> Rc<dyn Fn()> {
    Rc::new(move || s.open_file(path.clone()))
}

/// The `link` button: copies the path, `check` and "Copied" for two seconds.
#[component]
fn CopyPath(#[prop(required, static)] images: Images, #[prop(required, static)] path: String, #[prop(static)] labels: AssetsLabels) -> Element {
    let copied = images.copied;
    let this = path.clone();
    let is_copied = memo(move || copied.get() == this);
    effect!({
        if is_copied.get() {
            runtime_core::after_ms_scoped(COPIED_MS, move || copied.set(String::new()));
        }
    });
    let refused = labels.copy_path.clone();
    let press: Rc<dyn Fn()> = Rc::new(move || {
        let path = path.clone();
        let done = path.clone();
        copy_then(path, refused.clone(), move || images.copied.set(done));
    });
    let icon: Reactive<Option<IconData>> = rx!(Some(if is_copied.get() { CHECK } else { LINK })).into();
    ui! {
        match is_copied.get() {
            true => {
                Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center) {
                    IconButton(icon = icon.clone(), label = Some(labels.copied.clone()), on_click = press.clone(), variant = IconButtonVariant::Ghost, size = IconButtonSize::Sm)
                    Typography(content = labels.copied.clone(), kind = TypographyKind::Caption, muted = true)
                }
            }
            false => {
                IconButton(icon = icon.clone(), tooltip = Some(labels.copy_path.clone()), on_click = press.clone(), variant = IconButtonVariant::Ghost, size = IconButtonSize::Sm)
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
            justify_content: JustifyContent::Center,
            height: Length::Px(DROP_HEIGHT),
            border_width: 1.0,
            border_style: BorderStyle::Dashed,
            border_color: t.color.border(),
            border_radius: t.radius.md(),
        }
    }
}

stylesheet! {
    /// The drop zone while a file is dragged over the studio.
    DropActive<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            height: Length::Px(DRAG_HEIGHT),
            border_width: 1.0,
            border_style: BorderStyle::Solid,
            border_color: t.intent.primary.solid_bg(),
            background: t.intent.primary.soft_bg(),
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

stylesheet! {
    AssetText<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_width: Length::Px(0.0),
            gap: t.spacing.xs(),
        }
    }
}

stylesheet! {
    ThumbnailSeat<idea_ui::IdeaThemeRef> {
        base(_t) {
            width: Length::Px(THUMBNAIL),
            height: Length::Px(THUMBNAIL),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            overflow: Overflow::Hidden,
        }
    }
}
