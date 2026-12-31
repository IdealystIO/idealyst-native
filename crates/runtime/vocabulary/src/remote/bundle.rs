//! The bundle half: encode an `Element` into a [`Node`], keeping its
//! closures in a callback table the host calls by id.
//!
//! Compiled into a remote bundle (`--cfg idealyst_stream_guest`) and into
//! the codec's in-process tests (`remote-loopback`). The table is
//! thread-local and REFCOUNTED: every time an id crosses, its count goes up,
//! and every [`release`] from the host takes it down — so a stylesheet that
//! crosses once per node it styles is one entry, and a resend can never race
//! the host releasing an earlier copy (see [`register_sheet`]).

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{DynKind, Element};
use crate::a11y_prop::A11yProp;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::navigator::StackHeaderState;
use runtime_shared::{Action, SheetPart, StyleApplication, StyleRules, StyleSheet, VariantSet};
use runtime_world::Value;
use std::collections::HashMap;
use serde::Serialize;

use super::*;
use crate::prims::*;
use crate::style_attach::StyleProp;

/// A table entry: one closure (or held value) the host can reach by id.
enum Entry {
    /// `()` → `()`.
    Fire(Rc<dyn Fn()>),
    /// `()` → the getter's value, encoded by the getter.
    Get(Rc<dyn Fn() -> Vec<u8>>),
    /// `()` → `bool`.
    Changed(Rc<dyn Fn() -> bool>),
    /// `()` → [`Node`].
    Build(Rc<dyn Fn() -> Element>),
    /// `()` → `Vec<(WireKey, Cb)>`; each row's item is registered as an
    /// [`Entry::Item`].
    Items(Rc<dyn Fn() -> Vec<(runtime_scene::Key, Box<dyn Any>)>>),
    /// `(Cb)` → [`Node`]; consumes the item entry.
    Render(Rc<dyn Fn(Box<dyn Any>) -> Element>),
    /// A keyed row's item, waiting for `render` (or for the host to drop
    /// the row unrendered).
    Item(Option<Box<dyn Any>>),
    /// `(SheetPart, VariantSet)` → `StyleRules`.
    Sheet(Rc<StyleSheet>),
    /// Arguments → reply, both encoded by the closure (an app component's
    /// callback prop).
    Call(Rc<dyn Fn(&[u8]) -> Vec<u8>>),
}

struct Slot {
    entry: Entry,
    refs: u32,
}

#[derive(Default)]
struct Table {
    slots: HashMap<Cb, Slot>,
    next: Cb,
    /// Live sheet entries by sheet address, so a sheet keeps one id.
    sheets: HashMap<*const StyleSheet, Cb>,
}

runtime_tls::thread_local! {
    static TABLE: RefCell<Table> = RefCell::new(Table::default());
}

runtime_tls::thread_local! {
    /// The crossings being recorded — a tree being encoded ([`tree`]), an
    /// app component's props being sent ([`__props_begin`]) — innermost
    /// last, each with the first id it will register: everything
    /// registered from then until it closes is its own fresh range.
    /// The record itself is created on the first event that needs it: most
    /// crossings (an import whose props are plain values) record nothing
    /// beyond their id range, and this runs for every imported component.
    static CROSSING: RefCell<Vec<(Cb, Option<Box<Crossed>>)>> = const { RefCell::new(Vec::new()) };
}

/// Note a crossing that isn't a fresh registration, in the innermost
/// record only: an outer one gets it when the inner one's owner is encoded
/// into it (an import's props join the tree that encodes the import).
fn crossed(f: impl FnOnce(&mut Crossed)) {
    CROSSING.with(|c| {
        if let Some((_, top)) = c.borrow_mut().last_mut() {
            f(top.get_or_insert_with(Box::default));
        }
    });
}

/// Encode `element` as a reply: the tree, and what crossed with it (see
/// [`Crossed`]). Every reply that carries a tree uses this; an element
/// nested in one (an `Owned` boundary, an `Element` prop) is part of it.
pub fn tree(element: Element) -> Tree {
    let open = open_crossing();
    let node = encode(element);
    let (range, mut crossed) = close_crossing(open);
    add_range(&mut crossed.fresh, range);
    Tree { node, crossed }
}

/// Start recording a crossing: returns the first id it will register.
fn open_crossing() -> Cb {
    let first = TABLE.with(|t| t.borrow().next) + 1;
    CROSSING.with(|c| c.borrow_mut().push((first, None)));
    first
}

/// Stop recording the innermost crossing, opened at `first`: the range of
/// ids it registered, and what else crossed. The range is returned apart
/// (not pushed into `fresh`) so an import whose props registered nothing —
/// most of them — allocates nothing for it.
fn close_crossing(first: Cb) -> ((Cb, Cb), Crossed) {
    let (opened, crossed) = CROSSING.with(|c| c.borrow_mut().pop()).expect("an open crossing");
    debug_assert_eq!(opened, first, "crossings close innermost first");
    ((first, TABLE.with(|t| t.borrow().next)), crossed.map(|c| *c).unwrap_or_default())
}

/// Count `n` more re-crossings of `id`. Few distinct ids (a screen's
/// shared sheets), so a linear scan.
fn count_again(again: &mut Vec<(Cb, u32)>, id: Cb, n: u32) {
    match again.iter_mut().find(|(a, _)| *a == id) {
        Some((_, count)) => *count += n,
        None => again.push((id, n)),
    }
}

/// Add id range `r` to `ranges`: nothing when empty, merged into the last
/// when contiguous (consecutive imports' props usually are).
fn add_range(ranges: &mut Vec<(Cb, Cb)>, r: (Cb, Cb)) {
    if r.0 > r.1 {
        return;
    }
    match ranges.last_mut() {
        Some(last) if last.1.checked_add(1) == Some(r.0) => last.1 = r.1,
        _ => ranges.push(r),
    }
}

/// An import's props crossings, joining the innermost record. A props
/// range registered after that record opened is inside its own fresh
/// range already (the import was built while it was open — an `Element`
/// prop of another import), so only earlier ranges are added.
fn join_crossing(props: PropsCrossing) {
    CROSSING.with(|c| {
        if let Some((first, top)) = c.borrow_mut().last_mut() {
            let top = top.get_or_insert_with(Box::default);
            if props.range.1 < *first {
                add_range(&mut top.fresh, props.range);
            }
            for (id, n) in props.rest.again {
                count_again(&mut top.again, id, n);
            }
            top.scopes.extend(props.rest.scopes);
        }
    });
}

/// What sending an import's props registered: the id range, and any
/// re-crossings or scopes (almost always none).
struct PropsCrossing {
    range: (Cb, Cb),
    rest: Crossed,
}

fn register(entry: Entry) -> Cb {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.next = t.next.checked_add(1).expect("remote codec: callback ids exhausted");
        let id = t.next;
        t.slots.insert(id, Slot { entry, refs: 1 });
        id
    })
}

/// Register `sheet`, or count one more crossing of its existing id. The
/// count is what makes reuse safe: the host releases once per crossing it
/// received, so an id that crosses again before the host's release of an
/// earlier copy is still live when that release lands.
fn register_sheet(sheet: &Rc<StyleSheet>) -> Cb {
    let ptr = Rc::as_ptr(sheet);
    let existing = TABLE.with(|t| {
        let mut t = t.borrow_mut();
        let id = *t.sheets.get(&ptr)?;
        t.slots.get_mut(&id).expect("sheet index points at a live entry").refs += 1;
        Some(id)
    });
    if let Some(id) = existing {
        crossed(|c| count_again(&mut c.again, id, 1));
    }
    existing.unwrap_or_else(|| {
        let id = register(Entry::Sheet(sheet.clone()));
        TABLE.with(|t| t.borrow_mut().sheets.insert(ptr, id));
        id
    })
}

/// Number of live callback entries — what the codec's tests check for
/// leaks.
pub fn live_callbacks() -> usize {
    TABLE.with(|t| t.borrow().slots.len())
}

/// The live callback entries, as `(id, kind, crossings)` — for leak
/// diagnostics.
pub fn live_callback_kinds() -> Vec<(Cb, &'static str, u32)> {
    TABLE.with(|t| {
        let mut v: Vec<_> = t
            .borrow()
            .slots
            .iter()
            .map(|(id, s)| {
                let kind = match &s.entry {
                    Entry::Fire(_) => "fire",
                    Entry::Get(_) => "get",
                    Entry::Changed(_) => "changed",
                    Entry::Build(_) => "build",
                    Entry::Items(_) => "items",
                    Entry::Render(_) => "render",
                    Entry::Item(_) => "item",
                    Entry::Sheet(_) => "sheet",
                    Entry::Call(_) => "call",
                };
                (*id, kind, s.refs)
            })
            .collect();
        v.sort();
        v
    })
}

/// Run `f` on held item / snapshot `id` (an [`Entry::Item`]) without
/// consuming it: taken out for the call, so `f` may use the table.
fn with_item<R>(id: Cb, f: impl FnOnce(&dyn Any) -> R) -> Option<R> {
    let item = TABLE.with(|t| match t.borrow_mut().slots.get_mut(&id).map(|s| &mut s.entry) {
        Some(Entry::Item(item)) => item.take(),
        _ => None,
    })?;
    let r = f(&*item);
    TABLE.with(|t| {
        if let Some(Entry::Item(slot)) = t.borrow_mut().slots.get_mut(&id).map(|s| &mut s.entry) {
            *slot = Some(item);
        }
    });
    Some(r)
}

/// The host dropped one copy of `cb`.
pub fn release(cb: Cb) {
    // Out of the table first, dropped after: dropping a closure may drop
    // signals and run cleanups, which may re-enter the table.
    let dropped = TABLE.try_with(|t| {
        let mut t = t.borrow_mut();
        let slot = t.slots.get_mut(&cb)?;
        slot.refs -= 1;
        if slot.refs > 0 {
            return None;
        }
        let slot = t.slots.remove(&cb).expect("present");
        if let Entry::Sheet(sheet) = &slot.entry {
            t.sheets.remove(&Rc::as_ptr(sheet));
        }
        Some(slot)
    });
    drop(dropped);
}

/// Run callback `cb` with `args`, returning its encoded reply. Panics on an
/// unknown id or malformed arguments — the host and the bundle disagree
/// about the protocol, which is a bug, not a recoverable state.
pub fn invoke(cb: Cb, args: &[u8]) -> Vec<u8> {
    enum Call {
        Fire(Rc<dyn Fn()>),
        Get(Rc<dyn Fn() -> Vec<u8>>),
        Changed(Rc<dyn Fn() -> bool>),
        Build(Rc<dyn Fn() -> Element>),
        Items(Rc<dyn Fn() -> Vec<(runtime_scene::Key, Box<dyn Any>)>>),
        Render(Rc<dyn Fn(Box<dyn Any>) -> Element>),
        Sheet(Rc<StyleSheet>),
        Call(Rc<dyn Fn(&[u8]) -> Vec<u8>>),
    }
    // Clone the closure out and release the table before running it: every
    // callback may encode more nodes (registering entries) or drop some.
    let call = TABLE.with(|t| {
        let t = t.borrow();
        let slot = t.slots.get(&cb).unwrap_or_else(|| panic!("remote codec: the host called unknown callback {cb}"));
        match &slot.entry {
            Entry::Fire(f) => Call::Fire(f.clone()),
            Entry::Get(f) => Call::Get(f.clone()),
            Entry::Changed(f) => Call::Changed(f.clone()),
            Entry::Build(f) => Call::Build(f.clone()),
            Entry::Items(f) => Call::Items(f.clone()),
            Entry::Render(f) => Call::Render(f.clone()),
            Entry::Sheet(s) => Call::Sheet(s.clone()),
            Entry::Call(f) => Call::Call(f.clone()),
            Entry::Item(_) => panic!("remote codec: callback {cb} is a keyed item, not a callable"),
        }
    });
    let bad_args = |e: postcard::Error| -> ! { panic!("remote codec: arguments for callback {cb} do not decode: {e}") };
    match call {
        Call::Fire(f) => {
            f();
            Vec::new()
        }
        Call::Get(f) => f(),
        Call::Changed(f) => to_bytes(&f()),
        Call::Build(f) => to_bytes(&tree(f())),
        Call::Items(f) => {
            let rows: Vec<(WireKey, Cb)> =
                f().into_iter().map(|(key, item)| (key.into(), register(Entry::Item(Some(item))))).collect();
            to_bytes(&rows)
        }
        Call::Render(f) => {
            let item_id: Cb = from_bytes(args).unwrap_or_else(|e| bad_args(e));
            let item = TABLE.with(|t| match t.borrow_mut().slots.get_mut(&item_id).map(|s| &mut s.entry) {
                Some(Entry::Item(item)) => item.take(),
                _ => None,
            });
            let item = item.unwrap_or_else(|| panic!("remote codec: render of keyed item {item_id}, which is gone"));
            to_bytes(&tree(f(item)))
        }
        Call::Call(f) => f(args),
        Call::Sheet(sheet) => {
            let (part, variants): (SheetPart, VariantSet) = from_bytes(args).unwrap_or_else(|e| bad_args(e));
            let rules = sheet
                .eval_part(&part, &variants)
                .unwrap_or_else(|| panic!("remote codec: the host asked sheet {cb} for {part:?}, which it does not have"));
            to_bytes(&rules)
        }
    }
}

// ---------------------------------------------------------------------------
// App components, by name
// ---------------------------------------------------------------------------

/// An app component used from a bundle: what [`import`] builds. Never
/// mounted — only ever encoded into a [`Node::Import`].
pub struct ImportPrim {
    pub name: String,
    pub props: Vec<u8>,
    /// What sending the props registered (callbacks, getters…): handed to
    /// the tree that encodes this, so an app that can't decode the props
    /// still releases them. `None` once encoded.
    crossed: Option<PropsCrossing>,
}

impl Drop for ImportPrim {
    /// Built but never encoded (the element was dropped bundle-side): the
    /// props' callbacks never crossed, so nothing will release them.
    fn drop(&mut self) {
        if let Some(PropsCrossing { range: (first, last), rest }) = self.crossed.take() {
            let again = rest.again.into_iter().flat_map(|(id, n)| std::iter::repeat_n(id, n as usize));
            for id in (first..=last).chain(again) {
                release(id);
            }
        }
    }
}

/// Use the app's component `name` here, with these props and children. The
/// app must have registered it (`remote::host::register_import`) with props
/// that decode from what `props` serializes to.
pub fn import(name: &str, props: &impl Serialize, children: Vec<Element>) -> Element {
    runtime_scene::item(ImportPrim { name: name.to_owned(), props: to_bytes(props), crossed: None }, children)
}

// ---------------------------------------------------------------------------
// Encode
// ---------------------------------------------------------------------------

#[track_caller]
fn refuse(what: &str, field: &str) -> ! {
    panic!(
        "remote component: `{what}`'s `{field}` can't cross to the host yet — the remote codec \
         does not carry it (runtime-vocabulary src/remote)"
    )
}

/// Encode `element` for the host, registering its closures.
pub fn encode(element: Element) -> Node {
    match element {
        Element::Item { data, children, .. } => encode_item(data, children),
        Element::Fragment(children) => Node::Fragment(encode_all(children)),
        Element::Dyn(spec) => {
            let (kind, retire) = spec.into_parts();
            if retire.is_some() {
                refuse("dyn hole", "retire hook");
            }
            match kind {
                DynKind::Plain(build) => Node::Dyn { build: register(Entry::Build(Rc::from(build))) },
                DynKind::Guarded { changed, build } => Node::Guarded {
                    changed: register(Entry::Changed(Rc::from(changed))),
                    build: register(Entry::Build(Rc::from(build))),
                },
            }
        }
        Element::Keyed { items, render } => Node::Keyed {
            items: register(Entry::Items(Rc::from(items))),
            render: register(Entry::Render(Rc::from(render))),
        },
        Element::Owned { element, owned } => {
            let scope = runtime_world::remote_guest::release_scope(owned);
            if scope != 0 {
                crossed(|c| c.scopes.push(scope));
            }
            Node::Owned { scope, element: Box::new(encode(*element)) }
        }
        Element::Many { data } => match data.downcast_ref::<PrimCell<RepeatPrim>>() {
            Some(cell) => {
                let RepeatPrim { count, row_builder } = cell.take();
                Node::Repeat { count, row: handler(move |i: &usize| tree(row_builder(*i))) }
            }
            None => refuse("a multi-node primitive", "payload"),
        },
    }
}

fn encode_all(children: Vec<Element>) -> Vec<Node> {
    children.into_iter().map(encode).collect()
}

fn encode_item(data: Box<dyn Any>, children: Vec<Element>) -> Node {
    let data = match data.downcast::<ImportPrim>() {
        Ok(mut import) => {
            // The props' crossings join the tree encoding this.
            if let Some(props) = import.crossed.take() {
                join_crossing(props);
            }
            let (name, props) = (std::mem::take(&mut import.name), std::mem::take(&mut import.props));
            return Node::Import { name, props, children: encode_all(children) };
        }
        Err(data) => data,
    };
    if let Some(cell) = data.downcast_ref::<PrimCell<ViewPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::handles::ViewHandle::new(n, &super::handles::REMOTE_OPS));
        return Node::View {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            safe_area: val_map(p.safe_area.map_or(Value::Const(runtime_shared::SafeAreaSides::NONE), |v| *v), |s| s.0),
            preserves_focus: val(p.preserves_focus.map_or(Value::Const(false), |v| *v)),
            keeps_keyboard: p.keeps_keyboard,
            is_container: p.is_container,
            keyboard_avoid: p.keyboard_avoid.map(|k| (val(k.behavior), val(k.animated))),
            on_touch: p.on_touch.map(|f| handler(move |e| f(e))),
            on_wheel: p.on_wheel.map(|f| handler(move |e| f(e))),
            on_hover: p.on_hover.map(|f| handler(move |h: &bool| f(*h))),
            on_focus: p.on_focus.map(|f| handler(move |h: &bool| f(*h))),
            focusable: p.focusable.map(|v| val(*v)),
            on_key_down: p.on_key_down.map(|f| handler(move |e| f(e))),
            on_key_up: p.on_key_up.map(|f| handler(move |e| f(e))),
            on_text: p.on_text.map(|f| handler(move |e| f(e))),
            on_focus_change: p.on_focus_change.map(|f| handler(move |h: &bool| f(*h))),
            on_file_drop: p.on_file_drop.map(|f| handler(move |e: &WireFileDrop| f(&file_drop(e)))),
            on_mount: super::handles::fill(p.on_mount, |n| runtime_shared::handles::ViewHandle::new(n, &super::handles::REMOTE_OPS)),
            anchor: p.anchor.as_ref().and_then(|a| a.name.clone()),
            scroll_margin_top: p.anchor.and_then(|a| a.scroll_margin_top).map(val),
            children: encode_all(children),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<PressablePrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::handles::PressableHandle::new(n, &super::handles::REMOTE_OPS));
        return Node::Pressable {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            on_press: register(Entry::Fire(p.on_press)),
            activation: val(p.activation),
            on_hover: p.on_hover.map(|f| handler(move |h: &bool| f(*h))),
            on_focus: p.on_focus.map(|f| handler(move |h: &bool| f(*h))),
            disabled: p.disabled.map(val),
            a11y_state: p.a11y_state.map(|state| {
                val(match state {
                    Value::Const(t) => Value::Const(t.bits()),
                    Value::Dyn(f) => Value::Dyn(Box::new(move || f().bits())),
                })
            }),
            preserves_focus: val(p.preserves_focus),
            children: encode_all(children),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<TextPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::handles::TextHandle::new(n, &super::handles::REMOTE_OPS));
        let content = match p.content {
            TextSourceProp::Value(v) => TextContent::Value(val(v)),
            // The f-string fast path exists for JS-binding backends (web),
            // where a remote component is never used; everywhere else the
            // text handler runs the same `compute_fallback`.
            TextSourceProp::JsBinding(b) => TextContent::Value(getter(b.compute_fallback)),
            TextSourceProp::Runs(runs) => TextContent::Runs(val(runs)),
        };
        return Node::Text {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            content,
            selectable: val(p.selectable),
            on_link: p.on_link.map(|f| handler(move |target: &String| f(target.clone()))),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<ButtonPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::handles::ButtonHandle::new(n, &super::handles::REMOTE_OPS));
        return Node::Button {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            label: val(p.label),
            on_press: action(p.on_press),
            leading_icon: p.leading_icon.map(|i| val_map(i, WireIcon::from)),
            trailing_icon: p.trailing_icon.map(|i| val_map(i, WireIcon::from)),
            disabled: p.disabled.map(val),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<ImagePrim>>() {
        let p = cell.take();
        if p.bytes.is_some() {
            refuse("image", "bytes");
        }
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::image::ImageHandle::new(n, &super::handles::REMOTE_OPS));
        return Node::Image {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            src: val(p.src),
            alt: val(p.alt),
            on_load: p.on_load.map(|f| handler(move |e| f(e))),
            on_error: p.on_error.map(|f| handler(move |_: &()| f())),
            asset: p.asset.map(WireAsset::from),
            srcset: p.srcset.map(val),
            loading: p.loading,
            fetch_priority: p.fetch_priority,
            size: p.size.map(val),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<IconPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::icon::IconHandle::new(n, &super::handles::REMOTE_OPS));
        return Node::Icon {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            data: val_map(p.data, WireIcon::from),
            color: p.color.map(val),
            stroke: p.stroke.map(val),
            draw_in: p.draw_in,
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<LinkPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::link::LinkHandle::new(n, &super::handles::REMOTE_OPS));
        return Node::Link {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            url: val(p.url),
            // The route's name; its typed params cross as the url, which
            // the app's navigator parses (`ParamsFromUrl`).
            route: p.route_link.map(|r| r.name.to_owned()),
            external: p.external,
            target: val(p.target),
            anchor: p.anchor.map(val),
            on_activate: p.on_activate.map(|f| register(Entry::Fire(f))),
            children: encode_all(children),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<TogglePrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::toggle::ToggleHandle::new(n, &super::handles::REMOTE_OPS));
        let f = p.on_change;
        return Node::Toggle {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            value: val(p.value),
            on_change: handler(move |v: &bool| f(*v)),
            disabled: p.disabled.map(val),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<SliderPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::slider::SliderHandle::new(n, &super::handles::REMOTE_OPS));
        let f = p.on_change;
        return Node::Slider {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            value: val(p.value),
            on_change: handler(move |v: &f32| f(*v)),
            min: val(p.min),
            max: val(p.max),
            step: p.step.map(val),
            disabled: p.disabled.map(val),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<ActivityIndicatorPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::activity_indicator::ActivityIndicatorHandle::new(n, &super::handles::REMOTE_OPS));
        return Node::ActivityIndicator { common: common(p.test_id, p.style, p.a11y).with_fill(fill), size: val(p.size), color: p.color.map(val) };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<TextInputPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(autofocus_fill(p.autofocus, p.ref_fill, |h: &runtime_shared::primitives::text_input::TextInputHandle| h.focus()), |n| runtime_shared::primitives::text_input::TextInputHandle::new(n, &super::handles::REMOTE_OPS));
        let f = p.on_change;
        return Node::TextInput {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            value: val(p.value),
            on_change: handler(move |v: &String| f(v.clone())),
            on_key_down: p.on_key_down.map(|f| handler(move |e| f(e))),
            on_blur: p.on_blur.map(|f| handler(move |_: &()| f())),
            on_focus: p.on_focus.map(|f| handler(move |v: &bool| f(*v))),
            on_paste: p.on_paste.map(paste_handler),
            placeholder: val(p.placeholder),
            secure: val(p.secure),
            keyboard: val(p.keyboard),
            content_sensitivity: val(p.content_sensitivity),
            return_key: val(p.return_key),
            placeholder_color: val(p.placeholder_color),
            disabled: p.disabled.map(val),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<TextAreaPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(autofocus_fill(p.autofocus, p.ref_fill, |h: &runtime_shared::primitives::text_area::TextAreaHandle| h.focus()), |n| runtime_shared::primitives::text_area::TextAreaHandle::new(n, &super::handles::REMOTE_OPS));
        let f = p.on_change;
        return Node::TextArea {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            value: val(p.value),
            on_change: handler(move |v: &String| f(v.clone())),
            on_key_down: p.on_key_down.map(|f| handler(move |e| f(e))),
            on_selection_change: p.on_selection_change.map(|f| handler(move |r: &std::ops::Range<usize>| f(r.clone()))),
            on_paste: p.on_paste.map(paste_handler),
            placeholder: val(p.placeholder),
            placeholder_color: val(p.placeholder_color),
            wrap: val(p.wrap),
            min_rows: p.min_rows.map(val),
            max_rows: p.max_rows.map(val),
            return_key: val(p.return_key),
            disabled: p.disabled.map(val),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<ScrollViewPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::scroll_view::ScrollViewHandle::new(n, &super::handles::REMOTE_OPS));
        return Node::ScrollView {
            common: common(p.test_id, p.style, p.a11y).with_fill(fill),
            axis: p.axis,
            on_scroll: p.on_scroll.map(|f| handler(move |&(x, y): &(f32, f32)| f(x, y))),
            on_end_reached: p.on_end_reached.map(|f| register(Entry::Fire(f))),
            end_reached_threshold: val(p.end_reached_threshold),
            safe_area: p.safe_area.map(|s| val_map(s, |s| s.0)),
            bounces: p.bounces.map(val),
            always_bounce: p.always_bounce.map(val),
            scroll_padding_top: p.scroll_padding_top.map(val),
            children: encode_all(children),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<PresencePrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::presence::PresenceHandle::new(n, &super::handles::REMOTE_OPS));
        let child: Rc<dyn Fn() -> Element> = Rc::from(p.child);
        return Node::Presence {
            test_id: p.test_id.map(std::borrow::Cow::into_owned),
            a11y: wire_a11y_prop(p.a11y).map(Box::new),
            fill,
            child: register(Entry::Build(child)),
            present: register(Entry::Changed(p.present)),
            enter: p.enter.map(val),
            exit: p.exit.map(val),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<PortalPrim>>() {
        use runtime_shared::primitives::portal::PortalTarget;
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::portal::PortalHandle::new(n, &super::handles::REMOTE_OPS));
        // A live target registers its `rect` callback per reply, released
        // when the app drops that target.
        fn wire_target(target: PortalTarget) -> WirePortalTarget {
            match target {
                PortalTarget::Viewport(v) => WirePortalTarget::Viewport(v),
                PortalTarget::Named(n) => WirePortalTarget::Named(n.to_owned()),
                PortalTarget::Anchor { target, side, align, offset, collision_insets: i } => WirePortalTarget::Anchor {
                    rect: handler(move |_: &()| target.rect()),
                    side,
                    align,
                    offset,
                    collision_insets: [i.top, i.right, i.bottom, i.left],
                },
            }
        }
        let target = val_map(p.target, wire_target);
        return Node::Portal {
            target,
            fill,
            on_dismiss: p.on_dismiss.map(|f| register(Entry::Fire(f))),
            on_back: p.on_back.map(|f| register(Entry::Fire(f))),
            trap_focus: val(p.trap_focus),
            style: p.style.map(|s| Box::new(style_prop(s))),
            a11y: wire_a11y_prop(p.a11y).map(Box::new),
            children: encode_all(children),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<VirtualizerPrim>>() {
        use runtime_shared::primitives::virtualizer::ItemSize;
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::virtualizer::VirtualizerHandle::new(n, &super::handles::REMOTE_OPS));
        let (count, key, render) = (p.item_count, p.item_key, p.render_item);
        let (measured, size) = match p.item_size {
            ItemSize::Known(f) => (false, f),
            ItemSize::Measured(f) => (true, f),
        };
        return Node::Virtualizer {
            common: common(None, p.style, p.a11y.into()).with_fill(fill),
            item_count: handler(move |_: &()| count()),
            item_key: handler(move |i: &usize| key(*i)),
            measured,
            item_size: handler(move |i: &usize| size(*i)),
            render_item: handler(move |i: &usize| tree(render(*i))),
            item_diff: p.item_diff.map(|d| {
                let (capture, differs) = (d.capture, d.differs);
                (
                    handler(move |i: &usize| capture(*i).map(|snap| register(Entry::Item(Some(snap))))),
                    handler(move |&(snap, i): &(Cb, usize)| {
                        with_item(snap, |s| differs(s, i))
                            .unwrap_or_else(|| panic!("remote codec: diff against snapshot {snap}, which is gone"))
                    }),
                )
            }),
            overscan: val(p.overscan),
            layout: p.layout,
            lanes: p.lanes.map(val),
            main_spacing: p.main_spacing.map(val),
            cross_spacing: p.cross_spacing.map(val),
            on_scroll: p.on_scroll.map(|f| handler(move |&(x, y): &(f32, f32)| f(x, y))),
            on_end_reached: p.on_end_reached.map(|f| register(Entry::Fire(f))),
            end_reached_threshold: val(p.end_reached_threshold),
            safe_area: p.safe_area.map(|s| val_map(s, |s| s.0)),
            anchor: p.anchor.anchor,
            on_start_reached: p.anchor.on_start_reached.map(|f| register(Entry::Fire(f))),
            start_reached_threshold: p.anchor.start_reached_threshold,
            start_reached_live: p.start_reached_threshold.map(val),
            on_at_end: p.anchor.on_at_end.map(|f| handler(move |v: &bool| f(*v))),
            content_inset_start: p.content_inset_start.map(val),
            content_inset_end: p.content_inset_end.map(val),
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<VirtualGridPrim>>() {
        let p = cell.take();
        let fill = super::handles::fill(p.ref_fill, |n| runtime_shared::primitives::virtual_grid::VirtualGridHandle::new(n, &super::handles::REMOTE_OPS));
        let (cols, rows, cw, rh, key, render) =
            (p.col_count, p.row_count, p.col_width, p.row_height, p.cell_key, p.render_cell);
        return Node::VirtualGrid {
            common: common(None, p.style, p.a11y.into()).with_fill(fill),
            col_count: handler(move |_: &()| cols()),
            row_count: handler(move |_: &()| rows()),
            col_width: handler(move |i: &usize| cw(*i)),
            row_height: handler(move |i: &usize| rh(*i)),
            cell_key: handler(move |&(r, c): &(usize, usize)| key(r, c)),
            render_cell: handler(move |&(r, c): &(usize, usize)| tree(render(r, c))),
            overscan: p.overscan,
            on_scroll: p.on_scroll.map(|f| handler(move |&(x, y): &(f32, f32)| f(x, y))),
            frozen: p.frozen,
        };
    }
    if let Some(app) = data.downcast_ref::<AppElement>() {
        return Node::App { id: app.0 };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<StackNavigatorPrim>>() {
        let p = cell.take();
        let (presenters, presentations) = wire_presentations(p.presentations, p.screen_header);
        let screen_behavior = p.screen_behavior.map(|behavior_of| {
            handler(move |options: &Option<Cb>| {
                options.and_then(screen_options).map(|o| {
                    let behavior = behavior_of(&*o);
                    (behavior.back_enabled, behavior.fullscreen)
                })
            })
        });
        let layout = p.layout.map(|f| {
            handler(move |nav: &Option<WireStackNav>| {
                let nav = nav.as_ref().map(import_stack_nav);
                let f = f.clone();
                tree(runtime_scene::component_scope(move || {
                    if let Some(nav) = nav {
                        runtime_world::provide(nav);
                    }
                    f()
                }))
            })
        });
        return Node::StackNavigator {
            config: nav_config(p.config),
            layout,
            retention: p.retention,
            style: p.style.map(|s| Box::new(style_prop(s))),
            a11y: wire_a11y(p.a11y).map(Box::new),
            on_handle: nav_fill(p.on_handle),
            nav_label: p.nav_label.map(str::to_owned),
            scroll_restoration: p.scroll_restoration,
            presenters,
            presentations,
            default_detail: p.default_detail.map(|d| WireDefaultDetail {
                route: d.route.to_owned(),
                url: d.url,
                push_when_narrowed: d.push_when_narrowed,
                back_leaves: d.back_leaves,
                fold_own_link: d.fold_own_link,
                in_fragment: d.in_fragment,
            }),
            screen_behavior,
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<SwapNavigatorPrim>>() {
        let p = cell.take();
        let layout = p.layout.map(|f| {
            handler(move |nav: &Option<WireSwapNav>| {
                let nav = nav.as_ref().map(import_swap_nav);
                let f = f.clone();
                tree(runtime_scene::component_scope(move || {
                    if let Some(nav) = nav {
                        runtime_world::provide(nav);
                    }
                    f()
                }))
            })
        });
        let select_args = p
            .select_args
            .into_iter()
            .map(|(route, f)| {
                let args = handler(move |_: &()| f().map(|(url, params)| (url, register(Entry::Item(Some(params))))));
                (route.to_owned(), args)
            })
            .collect();
        return Node::SwapNavigator {
            config: nav_config(p.config),
            layout,
            mount_policy: p.mount_policy,
            select_args,
            style: p.style.map(|s| Box::new(style_prop(s))),
            a11y: wire_a11y(p.a11y).map(Box::new),
            on_handle: nav_fill(p.on_handle),
            nav_label: p.nav_label.map(str::to_owned),
            back_history: p.back_history,
            scroll_restoration: p.scroll_restoration,
        };
    }
    if let Some(cell) = data.downcast_ref::<PrimCell<NavigatorOutletPrim>>() {
        let p = cell.take();
        return Node::NavigatorOutlet {
            style: p.style.map(|s| Box::new(style_prop(s))),
            a11y: wire_a11y(p.a11y).map(Box::new),
        };
    }
    let name = crate::remote::crossing((*data).type_id()).map_or_else(
        || runtime_scene::payload_type_name((*data).type_id()).unwrap_or("an unknown payload"),
        Crossing::name,
    );
    panic!(
        "remote component: primitive `{name}` can't cross to the host — the remote codec does not \
         carry it (see runtime-vocabulary src/remote `crossing`)"
    )
}

/// `autofocus` crosses as a handle call, not a wire field: when it is set,
/// the ref fill (made one if the author asked for none) first calls
/// `focus()` on the app's handle, then hands it to the author's own fill.
/// An app of any age already answers `HandleCall::Focus` (level 0), and
/// the app's `focus()` is attach-safe — so a bundle using `autofocus`
/// needs nothing new from the app, and the encoded `Node` stays the shape
/// an older app decodes. Focus runs before the author's fill, as the
/// native mount handler orders it, so an `on_handle` that blurs wins.
fn autofocus_fill<H: 'static>(
    autofocus: bool,
    ref_fill: Option<Box<dyn FnOnce(H)>>,
    focus: fn(&H),
) -> Option<Box<dyn FnOnce(H)>> {
    if !autofocus {
        return ref_fill;
    }
    Some(Box::new(move |h: H| {
        focus(&h);
        if let Some(f) = ref_fill {
            f(h);
        }
    }))
}

fn common(test_id: Option<crate::TestId>, style: Option<StyleProp>, a11y: A11yProp) -> Common {
    Common {
        test_id: test_id.map(std::borrow::Cow::into_owned),
        style: style.map(|s| Box::new(style_prop(s))),
        a11y: wire_a11y_prop(a11y).map(Box::new),
        fill: None,
    }
}

fn getter<T: Serialize + 'static>(f: Rc<dyn Fn() -> T>) -> Val<T> {
    Val::Dyn(register(Entry::Get(Rc::new(move || to_bytes(&f())))))
}

/// An event handler: the host calls it with the encoded event `A` and
/// decodes its encoded reply `R`.
fn handler<A, R>(f: impl Fn(&A) -> R + 'static) -> Cb
where
    A: serde::de::DeserializeOwned,
    R: Serialize,
{
    register(Entry::Call(Rc::new(move |args: &[u8]| {
        let event: A = from_bytes(args).unwrap_or_else(|e| panic!("remote codec: an event does not decode: {e}"));
        to_bytes(&f(&event))
    })))
}

/// A `Value<T>` crossing as `W` (for a `T` that can't serialize as is).
fn val_map<T: 'static, W: Serialize + 'static>(v: Value<T>, map: fn(T) -> W) -> Val<W> {
    match v {
        Value::Const(v) => Val::Const(map(v)),
        Value::Dyn(f) => Val::Dyn(register(Entry::Get(Rc::new(move || to_bytes(&map(f())))))),
    }
}

/// The bundle side of `on_paste` (the primitives', and an app component's
/// `on_paste` prop): rebuild the event (a pasted item's bytes as
/// [`FileBytes`](runtime_shared::FileBytes)), run the author's handler, and
/// reply whether it skipped the text.
pub(crate) fn paste_handler(f: runtime_shared::PasteHandler) -> Cb {
    handler(move |w: &WirePaste| {
        let files = w
            .files
            .iter()
            .map(|p| runtime_shared::DroppedFile {
                name: p.name.clone(),
                mime: p.mime.clone(),
                size: p.size,
                path: p.path.clone(),
                source: p.bytes.clone().map(|b| {
                    Rc::new(runtime_shared::FileBytes(std::sync::Arc::new(b))) as Rc<dyn std::any::Any>
                }),
            })
            .collect();
        let ev = runtime_shared::PasteEvent::new(files, w.has_text);
        f(&ev);
        ev.text_skipped()
    })
}

/// A file drop as the bundle's handler sees it. Native files carry a
/// path; the web-only opaque `source` never crosses.
fn file_drop(e: &WireFileDrop) -> runtime_shared::file_drop::FileDropEvent {
    use runtime_shared::file_drop::{DroppedFile, FileDropEvent, FileDropPhase};
    let phase = match &e.phase {
        WireDropPhase::Entered => FileDropPhase::Entered,
        WireDropPhase::Exited => FileDropPhase::Exited,
        WireDropPhase::Dropped(files) => FileDropPhase::Dropped(
            files
                .iter()
                .map(|f| DroppedFile {
                    name: f.name.clone(),
                    mime: f.mime.clone(),
                    size: f.size,
                    path: f.path.clone(),
                    source: None,
                })
                .collect(),
        ),
    };
    FileDropEvent { phase, position: e.position }
}

fn val<T: Serialize + 'static>(v: Value<T>) -> Val<T> {
    match v {
        Value::Const(v) => Val::Const(v),
        Value::Dyn(f) => getter(Rc::from(f)),
    }
}

fn action(a: Action) -> WireAction {
    WireAction {
        fire: register(Entry::Fire(a.fire)),
        method: a.method.to_owned(),
        inputs: a.inputs,
        initial: runtime_shared::__serde_json::to_string(&a.initial)
            .unwrap_or_else(|e| panic!("remote codec: action `{}`'s initial values: {e}", a.method)),
        output: a.output,
    }
}

fn wire_a11y(a: AccessibilityProps) -> Option<A11y> {
    if a.is_default() {
        return None;
    }
    Some(A11y {
        label: a.label,
        hint: a.hint,
        role: a.role,
        traits: a.traits.bits(),
        hidden: a.hidden,
        live_region: a.live_region,
        actions: a.actions.into_iter().map(|act| (act.name, register(Entry::Fire(act.handler)))).collect(),
        identifier: a.identifier,
        heading_level: a.heading_level,
        live: None,
    })
}

/// [`wire_a11y`] for a prim's props, whose `a11y_*` setters may be live.
fn wire_a11y_prop(mut a: A11yProp) -> Option<A11y> {
    let live = a.resolve();
    let wire = wire_a11y(a.base);
    let Some(live) = live else {
        return wire;
    };
    let getter = register(Entry::Get(Rc::new(move || {
        let mut now = live.current();
        now.actions = Vec::new();
        to_bytes(&wire_a11y(now).unwrap_or_default())
    })));
    Some(A11y { live: Some(getter), ..wire.unwrap_or_default() })
}

fn style_prop(s: StyleProp) -> Style {
    match s {
        StyleProp::Static(rules) => Style::Rules(Rc::unwrap_or_clone(rules)),
        StyleProp::Dynamic(f) => {
            Style::Dynamic(register(Entry::Get(Rc::new(move || to_bytes::<StyleRules>(&f())))))
        }
        StyleProp::Sheet(app) => Style::Sheet(wire_app(*app)),
        StyleProp::SheetDynamic(f) => sheet_dynamic(Rc::from(f)),
        // The signal-class fast path is a web binding; its `compute` is the
        // exact fallback every other backend runs.
        StyleProp::SignalClass(spec) => sheet_dynamic(spec.compute),
        StyleProp::Preminted { .. } | StyleProp::PremintedDynamic { .. } => refuse(
            "style",
            "preminted class (premint is a web build step; a bundle's styles are never preminted)",
        ),
    }
}

fn sheet_dynamic(f: Rc<dyn Fn() -> StyleApplication>) -> Style {
    // The reply encodes an `App`, registering its sheet — inside the call,
    // so the sheet's crossing count is taken per reply the host receives.
    Style::SheetDynamic(register(Entry::Get(Rc::new(move || to_bytes(&wire_app(f()))))))
}

fn wire_app(app: StyleApplication) -> App {
    let computed = app.computed().map(|c| {
        let compute = c.compute.clone();
        (c.key.clone(), register(Entry::Get(Rc::new(move || to_bytes(&compute())))))
    });
    App {
        sheet: SheetRef { id: register_sheet(&app.sheet), shape: app.sheet.shape() },
        overrides: app.has_overrides().then(|| app.overrides.clone()),
        inline: app.inline().map(|r| (**r).clone()),
        computed,
        variants: app.variants,
    }
}

/// The bundle-side body of a `#[component(remote)]` mount export
/// (macro-emitted): decode the props the app wrote (`len` bytes in the
/// argument buffer), build the component, and reply with its encoded tree.
/// The props' imports belong to the scope that crosses as the tree's root,
/// so unmounting on the app side releases them.
#[cfg(idealyst_stream_guest)]
#[doc(hidden)]
pub fn __mount(len: u32, build: impl FnOnce(&mut &[u8]) -> Element) -> i64 {
    let args = super::wasm::take_args(len);
    let tree = runtime_scene::component_scope(|| build(&mut &args[..]));
    super::wasm::reply(to_bytes(&self::tree(tree)))
}

// ---------------------------------------------------------------------------
// App components (imports) — what `crate::__remote_import!` and the
// `ImportArg` impls use
// ---------------------------------------------------------------------------

/// Start sending an app component's props (`__remote_import!`): what
/// they register is recorded until [`import_component`].
#[doc(hidden)]
pub fn __props_begin() -> Cb {
    open_crossing()
}

/// Use the app's component `name` (its `#[component]` registration key)
/// with `props` encoded by its props' `ImportArg`, sent since `crossing`
/// ([`__props_begin`]).
#[doc(hidden)]
pub fn import_component(name: &'static str, props: Vec<u8>, crossing: Cb) -> Element {
    let (range, rest) = close_crossing(crossing);
    // Plain-value props register nothing: nothing to carry.
    let empty = range.0 > range.1 && rest.again.is_empty() && rest.scopes.is_empty();
    let crossed = (!empty).then_some(PropsCrossing { range, rest });
    runtime_scene::item(ImportPrim { name: name.to_owned(), props, crossed }, Vec::new())
}

/// A getter the app can call (a live `Reactive` prop).
#[doc(hidden)]
pub fn register_getter(f: impl Fn() -> Vec<u8> + 'static) -> Cb {
    register(Entry::Get(Rc::new(f)))
}

/// A callback the app can call with encoded arguments.
#[doc(hidden)]
pub fn register_call(f: Rc<dyn Fn(&[u8]) -> Vec<u8>>) -> Cb {
    register(Entry::Call(f))
}

/// A stylesheet, as it crosses (one entry per sheet, refcounted).
#[doc(hidden)]
pub fn sheet_ref(sheet: &Rc<StyleSheet>) -> SheetRef {
    SheetRef { id: register_sheet(sheet), shape: sheet.shape() }
}

// ---------------------------------------------------------------------------
// `#[host_fn]` calls from a bundle (what its bundle stub calls)
// ---------------------------------------------------------------------------

/// Call a SYNC host function: `import` hands the encoded arguments to the
/// app, which runs the function and writes its encoded reply into this
/// bundle's argument buffer (`idealyst_ui_alloc`), returning its length.
#[cfg(idealyst_stream_guest)]
#[doc(hidden)]
pub fn host_fn_sync(args: &[u8], import: impl FnOnce(*const u8, u32) -> i64) -> Vec<u8> {
    let len = import(args.as_ptr(), args.len() as u32);
    super::wasm::take_args(len as u32)
}

/// What an ASYNC `#[host_fn]` returns in a bundle: a future that resolves
/// when the app's function does. The app runs the real future on its own
/// executor and, when it completes, calls back into this bundle with the
/// encoded result (a one-shot callback, released by the app after the
/// call). Drive it like the native future —
/// `spawn_then(take_photo(opts), move |photo| …)`; the bundle's executor
/// (`remote::wasm`) polls it.
///
/// If the bundle is stopped (it panicked) before the result arrives, the
/// app never calls back and the future simply never resolves.
#[cfg(idealyst_stream_guest)]
pub struct HostFuture<T> {
    name: &'static str,
    state: Rc<RefCell<HostReply>>,
    decode: fn(&[u8]) -> Option<T>,
}

#[cfg(idealyst_stream_guest)]
#[derive(Default)]
struct HostReply {
    bytes: Option<Vec<u8>>,
    waker: Option<std::task::Waker>,
}

#[cfg(idealyst_stream_guest)]
impl<T> HostFuture<T> {
    #[doc(hidden)]
    pub fn start(
        name: &'static str,
        args: Vec<u8>,
        decode: fn(&[u8]) -> Option<T>,
        import: impl FnOnce(*const u8, u32, u32),
    ) -> Self {
        let state = Rc::new(RefCell::new(HostReply::default()));
        let filled = state.clone();
        let then = register_call(Rc::new(move |reply: &[u8]| {
            // Taken out before waking: the wake may poll this future at once.
            let waker = {
                let mut s = filled.borrow_mut();
                s.bytes = Some(reply.to_vec());
                s.waker.take()
            };
            if let Some(w) = waker {
                w.wake();
            }
            Vec::new()
        }));
        import(args.as_ptr(), args.len() as u32, then);
        HostFuture { name, state, decode }
    }
}

#[cfg(idealyst_stream_guest)]
impl<T> std::future::Future for HostFuture<T> {
    type Output = T;
    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<T> {
        let mut s = self.state.borrow_mut();
        match s.bytes.take() {
            Some(bytes) => std::task::Poll::Ready((self.decode)(&bytes).unwrap_or_else(|| {
                panic!(
                    "host_fn `{}`: the result does not decode — the load-time schema check should have refused this bundle",
                    self.name
                )
            })),
            None => {
                s.waker = Some(cx.waker().clone());
                std::task::Poll::Pending
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Navigators a bundle defines
// ---------------------------------------------------------------------------

/// A navigator's screens. Typed params stay in the bundle as held items
/// (`Entry::Item`): `from_segments` makes one, `build` consumes one.
fn nav_config(c: crate::prims::NavConfig) -> WireNavConfig {
    let screens = c
        .screens
        .into_iter()
        .map(|(name, e)| {
            let (build, from) = (e.build, e.from_segments);
            WireScreenEntry {
                name: name.to_owned(),
                path: e.path.to_owned(),
                order: e.order,
                build: handler(move |p: &WireParams| {
                    let params = match *p {
                        WireParams::Item(item) => take_item(item)
                            .unwrap_or_else(|| panic!("remote codec: a screen build for params {item}, which are gone")),
                        WireParams::Unit => Box::new(()),
                    };
                    let screen = build(params);
                    WireScreen {
                        element: tree(screen.element),
                        options: screen.options.map(|o| register(Entry::Item(Some(Box::new(o))))),
                    }
                }),
                from_segments: handler(move |segs: &HashMap<String, String>| {
                    from(segs).map(|params| register(Entry::Item(Some(params))))
                }),
            }
        })
        .collect();
    WireNavConfig { initial: c.initial.to_owned(), initial_path: c.initial_path.to_owned(), screens }
}

/// In a bundle's tree, where an element the app builds goes (`Node::App`).
struct AppElement(u32);

fn app_element(id: u32) -> Element {
    runtime_scene::item(AppElement(id), Vec::new())
}

/// A stack's presentations as they cross: each presenter once, and the
/// routes pointing at them.
fn wire_presentations(
    presentations: HashMap<&'static str, Presentation>,
    header_of: Option<HeaderOf>,
) -> (Vec<WirePresenter>, Vec<WirePresentation>) {
    let mut presenters: Vec<Presenter> = Vec::new();
    let mut index = |presenter: Option<&Presenter>| {
        let presenter = presenter?;
        let at = presenters.iter().position(|p| p == presenter).unwrap_or_else(|| {
            presenters.push(presenter.clone());
            presenters.len() - 1
        });
        Some(at as u32)
    };
    let mut wired: Vec<(&'static str, Presentation)> = presentations.into_iter().collect();
    // The map's order is random per process; the wire's needn't be.
    wired.sort_by_key(|(route, _)| *route);
    let wired = wired
        .into_iter()
        .map(|(route, p)| {
            let wide = p.presenter_at(BREAKPOINTS.last().copied());
            let compact = p.presenter_at(BREAKPOINTS.first().copied());
            // Where the form changes. With one form at every width it
            // doesn't matter which rank is sent.
            let from = BREAKPOINTS.iter().position(|bp| p.presenter_at(Some(*bp)) == wide).unwrap_or(0);
            WirePresentation {
                route: route.to_owned(),
                wide: index(wide),
                compact: index(compact),
                from: from as u8,
                in_fragment: p.fragment_setting() != Some(false),
            }
        })
        .collect();
    let presenters = presenters
        .into_iter()
        .map(|presenter| {
            let (modal, exit_ms, header_of) = (presenter.is_modal(), presenter.exit_duration_ms(), header_of.clone());
            let build = handler(move |w: &WirePresented| {
                let presented = import_presented(w, header_of.clone());
                let presenter = presenter.clone();
                tree(runtime_scene::component_scope(move || {
                    runtime_world::provide(presented.clone());
                    presenter.build(presented)
                }))
            });
            WirePresenter { build, modal, exit_ms }
        })
        .collect();
    (presenters, wired)
}

/// A stack SDK's reader of a screen's header (`StackNavigatorPrim`).
type HeaderOf = Rc<dyn Fn(&dyn Any) -> StackHeaderState>;

fn import_presented(w: &WirePresented, header_of: Option<HeaderOf>) -> Presented {
    use runtime_world::remote_guest::import_signal;
    let chrome = import_signal(w.chrome, nav_codecs::chrome());
    let (dismiss, back) = (super::handles::app_call(w.dismiss), super::handles::app_call(w.back));
    let outlet = w.outlet;
    Presented::new(
        import_signal(w.open, signal_codec::<bool>()).read_only(),
        import_signal(w.can_dismiss, signal_codec::<bool>()).read_only(),
        import_signal(w.depth, signal_codec::<usize>()).read_only(),
        import_signal(w.keeps_open, signal_codec::<bool>()).read_only(),
        w.enter,
        Rc::new(move || {
            dismiss(&[]);
        }),
        Rc::new(move || {
            back(&[]);
        }),
        Rc::new(move || app_element(outlet)),
        Rc::new(move || {
            let chrome = chrome.get();
            match (&header_of, chrome.options.as_deref()) {
                (Some(header_of), Some(options)) => header_of(options),
                _ => StackHeaderState::default(),
            }
        }),
        Rc::new(move || chrome.get()),
    )
}

/// A navigator's `on_handle`: the app fills it with its id for the real
/// navigator's handle.
fn nav_fill(f: Option<Box<dyn FnOnce(crate::prims::NavHandle)>>) -> Option<Cb> {
    let once = RefCell::new(Some(f?));
    Some(register_call(Rc::new(move |args: &[u8]| {
        let id: u32 = from_bytes(args).unwrap_or_else(|e| panic!("remote codec: a navigator id does not decode: {e}"));
        if let Some(f) = once.borrow_mut().take() {
            f(super::handles::nav_proxy(id));
        }
        Vec::new()
    })))
}

/// Take held item `id` out (consumed: the entry stays, emptied, until the
/// app releases it).
fn take_item(id: Cb) -> Option<Box<dyn Any>> {
    TABLE.with(|t| match t.borrow_mut().slots.get_mut(&id).map(|s| &mut s.entry) {
        Some(Entry::Item(item)) => item.take(),
        _ => None,
    })
}

/// A screen's chrome options held under `id` (a screen this bundle built).
pub(crate) fn screen_options(id: Cb) -> Option<Rc<dyn Any>> {
    with_item(id, |b| b.downcast_ref::<Rc<dyn Any>>().cloned()).flatten()
}

fn import_stack_nav(w: &WireStackNav) -> crate::prims::StackNav {
    use runtime_world::remote_guest::import_signal;
    let pop = super::handles::app_call(w.pop);
    let presented = w.presented;
    crate::prims::StackNav {
        active_route: import_signal(w.active_route, nav_codecs::route()),
        active_path: import_signal(w.active_path, signal_codec::<String>()),
        query: import_signal(w.query, nav_codecs::query()),
        front_path: import_signal(w.front_path, signal_codec::<String>()),
        depth: import_signal(w.depth, signal_codec::<usize>()),
        can_go_back: import_signal(w.can_go_back, signal_codec::<bool>()),
        pop: Rc::new(move || {
            pop(&[]);
        }),
        screen_chrome: import_signal(w.screen_chrome, nav_codecs::chrome()),
        presented: Rc::new(move || app_element(presented)),
    }
}

fn import_swap_nav(w: &WireSwapNav) -> crate::prims::SwapNav {
    use runtime_world::remote_guest::import_signal;
    let select = super::handles::app_call(w.on_select);
    let back = super::handles::app_call(w.back);
    crate::prims::SwapNav {
        active_route: import_signal(w.active_route, nav_codecs::route()),
        active_path: import_signal(w.active_path, signal_codec::<String>()),
        query: import_signal(w.query, nav_codecs::query()),
        on_select: Rc::new(move |route: &'static str| {
            select(&to_bytes(route));
        }),
        can_go_back: import_signal(w.can_go_back, signal_codec::<bool>()),
        back: Rc::new(move || {
            back(&[]);
        }),
    }
}
