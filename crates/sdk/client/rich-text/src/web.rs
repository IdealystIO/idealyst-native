//! Web: a `contenteditable` element, since a `<textarea>` can only show its
//! own characters. Text is text nodes under `white-space: pre-wrap` (a line
//! break is a `\n`, never a `<div>` or `<br>` of ours), and each chip is a
//! `<span contenteditable="false">` reading its label. Browsers already
//! treat a non-editable island as one unit: the caret steps over it and
//! Backspace or Delete removes all of it.
//!
//! The controller lives in one JS snippet, which keeps the DOM walking out
//! of the FFI. Positions cross as UTF-16 units of the display text, where a
//! chip is one unit (the U+FFFC it stands for). The browser's own editing
//! runs for typing and deletion; the edits it would do badly are done by
//! the controller instead: Enter inserts a `\n` text node (not a block),
//! a paste inserts plain text, a drop is refused, and copy or cut of a
//! selection with chips puts the source the chips stand for on the
//! clipboard.

use std::rc::{Rc, Weak};

use backend_web::WebBackend;
use runtime_shared::primitives::key::{KeyDownHandler, KeyEvent, KeyOutcome};
use runtime_shared::primitives::portal::ViewportRect;
use web_glue::dom::Node;
use web_glue::{Closure, JsCast, JsValue};

use crate::doc::Doc;
use crate::engine::{Engine, NativeEditor};

web_glue::import! {
    fn js_rte_mount(el: u32, on_change: u32, on_select: u32, on_press: u32, on_key: u32, on_copy: u32, on_history: u32, pp: usize, pl: usize, min_rows: u32) = "(el, onChange, onSelect, onPress, onKey, onCopy, onHistory, pp, pl, minRows) => {
        const e = G.get(el);
        const cb = { change: G.get(onChange), select: G.get(onSelect), press: G.get(onPress), key: G.get(onKey), copy: G.get(onCopy), history: G.get(onHistory) };
        e.contentEditable = 'true';
        e.setAttribute('role', 'textbox');
        e.setAttribute('aria-multiline', 'true');
        e.dataset.rte = '';
        const placeholder = pl ? G.str(pp, pl) : '';
        if (placeholder) { e.dataset.placeholder = placeholder; e.setAttribute('aria-placeholder', placeholder); }
        e.style.whiteSpace = 'pre-wrap';
        e.style.overflowWrap = 'break-word';
        e.style.outline = 'none';
        e.style.cursor = 'text';
        if (minRows) e.style.minHeight = 'calc(' + minRows + ' * 1lh)';
        if (!document.getElementById('idealyst-rte-style')) {
            const s = document.createElement('style');
            s.id = 'idealyst-rte-style';
            s.textContent = '[data-rte][data-empty]::before{content:attr(data-placeholder);color:GrayText;pointer-events:none;position:absolute}';
            document.head.appendChild(s);
        }
        const isChip = (n) => n.nodeType === 1 && n.dataset && n.dataset.rteChip !== undefined;
        const isTail = (n) => n.nodeType === 1 && n.dataset && n.dataset.rteTail !== undefined;
        // The display text the DOM holds. A <br> or block the browser added
        // reads as a line break, so the text stays right even before the
        // engine redraws it.
        const serialize = () => {
            let out = '';
            const walk = (n) => {
                for (const c of n.childNodes) {
                    if (c.nodeType === 3) out += c.data;
                    else if (isChip(c)) out += '\\uFFFC';
                    else if (isTail(c)) {}
                    else if (c.nodeName === 'BR') out += '\\n';
                    else {
                        const block = c.nodeName === 'DIV' || c.nodeName === 'P';
                        if (block && out.length && !out.endsWith('\\n')) out += '\\n';
                        walk(c);
                    }
                }
            };
            walk(e);
            return out;
        };
        // DOM point -> display offset.
        const offsetOf = (node, off) => {
            let count = 0, found = -1;
            const walk = (n) => {
                if (found >= 0) return;
                if (n === node && n.nodeType === 3) { found = count + off; return; }
                if (n === node) {
                    for (let i = 0; i < n.childNodes.length && i < off; i++) count += lengthOf(n.childNodes[i]);
                    found = count; return;
                }
                if (n.nodeType === 3) { count += n.data.length; return; }
                if (isChip(n)) { count += 1; return; }
                if (isTail(n)) return;
                if (n.nodeName === 'BR') { count += 1; return; }
                for (const c of n.childNodes) { walk(c); if (found >= 0) return; }
            };
            for (const c of e.childNodes) { walk(c); if (found >= 0) break; }
            if (node === e) { count = 0; for (let i = 0; i < off && i < e.childNodes.length; i++) count += lengthOf(e.childNodes[i]); return count; }
            return found >= 0 ? found : count;
        };
        const lengthOf = (n) => {
            if (n.nodeType === 3) return n.data.length;
            if (isChip(n) || n.nodeName === 'BR') return 1;
            if (isTail(n)) return 0;
            let s = 0; for (const c of n.childNodes) s += lengthOf(c); return s;
        };
        // Display offset -> DOM point.
        const pointOf = (target) => {
            let left = target;
            for (let i = 0; i < e.childNodes.length; i++) {
                const c = e.childNodes[i];
                const len = lengthOf(c);
                if (c.nodeType === 3 && left <= len) return [c, left];
                if (left === 0) return [e, i];
                if (left < len) {
                    return [e, i + 1];
                }
                left -= len;
            }
            return [e, e.childNodes.length];
        };
        const selection = () => {
            const s = window.getSelection();
            if (!s || !s.rangeCount) return null;
            const r = s.getRangeAt(0);
            if (!e.contains(r.startContainer) || !e.contains(r.endContainer)) return null;
            const a = offsetOf(r.startContainer, r.startOffset), b = offsetOf(r.endContainer, r.endOffset);
            return [Math.min(a, b), Math.max(a, b)];
        };
        const select = (a, b) => {
            const s = window.getSelection();
            if (!s) return;
            const r = document.createRange();
            const [sn, so] = pointOf(a), [en, eo] = pointOf(b);
            r.setStart(sn, so); r.setEnd(en, eo);
            s.removeAllRanges(); s.addRange(r);
        };
        const empty = () => { if (serialize().length) delete e.dataset.empty; else e.dataset.empty = ''; };
        const changed = () => { empty(); cb.change(serialize()); };
        // Replace the selection with `text` in the DOM and report it.
        const insert = (text) => {
            const s = window.getSelection();
            if (!s || !s.rangeCount) return;
            const r = s.getRangeAt(0);
            if (!e.contains(r.startContainer)) return;
            r.deleteContents();
            if (text.length) {
                const t = document.createTextNode(text);
                r.insertNode(t);
                r.setStartAfter(t);
            }
            r.collapse(true);
            s.removeAllRanges(); s.addRange(r);
            e.normalize();
            changed();
        };
        let last = '';
        const reportSelection = () => {
            const sel = selection();
            if (!sel) return;
            const k = sel[0] + ':' + sel[1];
            if (k === last) return;
            last = k;
            cb.select(sel[0], sel[1]);
        };
        e.addEventListener('beforeinput', (ev) => {
            const t = ev.inputType;
            if (t === 'insertParagraph' || t === 'insertLineBreak') { ev.preventDefault(); insert('\\n'); }
            else if (t === 'insertFromPaste' || t === 'insertFromDrop' || t === 'insertFromPasteAsQuotation') {
                ev.preventDefault();
                if (t !== 'insertFromDrop') insert(((ev.dataTransfer && ev.dataTransfer.getData('text/plain')) || '').replace(/\\r\\n?/g, '\\n'));
            }
            else if (t.startsWith('format')) ev.preventDefault();
            // The browser's history records edits the editor's redraws
            // invalidate; Undo and Redo from the Edit or context menu go to
            // the editor's own. The keys never get here (the keydown
            // handler prevents them).
            else if (t === 'historyUndo' || t === 'historyRedo') { ev.preventDefault(); cb.history(t === 'historyRedo'); }
        });
        e.addEventListener('input', changed);
        e.addEventListener('paste', (ev) => {
            // Safari does not route every paste through beforeinput.
            if (ev.defaultPrevented) return;
            ev.preventDefault();
            insert(((ev.clipboardData && ev.clipboardData.getData('text/plain')) || '').replace(/\\r\\n?/g, '\\n'));
        });
        const copy = (ev, cut) => {
            const sel = selection();
            if (!sel || sel[0] === sel[1] || !ev.clipboardData) return;
            ev.preventDefault();
            ev.clipboardData.setData('text/plain', cb.copy(sel[0], sel[1]));
            if (cut) insert('');
        };
        e.addEventListener('copy', (ev) => copy(ev, false));
        e.addEventListener('cut', (ev) => copy(ev, true));
        e.addEventListener('keydown', (ev) => {
            const sel = selection() || [0, 0];
            if (cb.key(ev, sel[0], sel[1])) ev.preventDefault();
        });
        e.addEventListener('click', (ev) => {
            const chip = ev.target && ev.target.closest && ev.target.closest('[data-rte-chip]');
            if (chip && e.contains(chip)) cb.press(offsetOf(e, Array.prototype.indexOf.call(e.childNodes, chip)));
        });
        document.addEventListener('selectionchange', reportSelection);
        e.__rte = { serialize, selection, select, insert, empty, isChip, detach: () => document.removeEventListener('selectionchange', reportSelection) };
    }";

    fn js_rte_render(el: u32, dp: usize, dl: usize, cp: usize, cl: usize, a: u32, b: u32, focused_only: u32) = "(el, dp, dl, cp, cl, a, b, focusedOnly) => {
        const e = G.get(el);
        const display = G.str(dp, dl);
        const chips = JSON.parse(G.str(cp, cl));
        const frag = document.createDocumentFragment();
        let run = '', k = 0;
        for (const ch of display) {
            if (ch === '\\uFFFC') {
                if (run) { frag.appendChild(document.createTextNode(run)); run = ''; }
                const c = chips[k++] || { label: '' };
                const s = document.createElement('span');
                s.contentEditable = 'false';
                s.dataset.rteChip = '';
                s.textContent = c.label;
                s.style.display = 'inline-block';
                s.style.whiteSpace = 'nowrap';
                s.style.padding = '0 ' + c.px + 'px';
                s.style.borderRadius = c.r + 'px';
                s.style.cursor = 'default';
                s.style.userSelect = 'all';
                s.style.lineHeight = 'inherit';
                if (c.bg) s.style.background = c.bg;
                if (c.fg) s.style.color = c.fg;
                frag.appendChild(s);
            } else run += ch;
        }
        if (run) frag.appendChild(document.createTextNode(run));
        // An editable box shows an empty last line only after a <br>.
        if (display.endsWith('\\n') || display.length === 0) {
            const br = document.createElement('br');
            br.dataset.rteTail = '';
            frag.appendChild(br);
        }
        e.replaceChildren(frag);
        e.__rte.empty();
        if (!focusedOnly || document.activeElement === e) e.__rte.select(a, b);
    }";

    fn js_rte_selection(el: u32) -> f64 = "(el) => { const s = G.get(el).__rte.selection(); return s ? s[0] * 4294967296 + s[1] : -1; }";
    fn js_rte_select(el: u32, a: u32, b: u32) = "(el, a, b) => { G.get(el).__rte.select(a, b); }";
    fn js_rte_insert(el: u32, p: usize, l: usize) = "(el, p, l) => { G.get(el).__rte.insert(G.str(p, l)); }";
    fn js_rte_focus(el: u32) = "(el) => { G.get(el).focus(); }";
    fn js_rte_blur(el: u32) = "(el) => { G.get(el).blur(); }";
    fn js_rte_select_all(el: u32) = "(el) => { const e = G.get(el); e.focus(); const r = document.createRange(); r.selectNodeContents(e); const s = window.getSelection(); s.removeAllRanges(); s.addRange(r); }";
    // The caret's rect. A collapsed range on an empty line has no box in
    // every engine, so a zero-width marker is measured there instead.
    fn js_rte_caret_rect(el: u32) -> u32 = "(el) => {
        const e = G.get(el);
        const s = window.getSelection();
        if (!e.isConnected || !s || !s.rangeCount || !e.contains(s.focusNode)) return 0;
        const r = document.createRange();
        r.setStart(s.focusNode, s.focusOffset);
        r.collapse(true);
        let rect = r.getBoundingClientRect();
        if (rect.width === 0 && rect.height === 0) {
            const m = document.createElement('span');
            m.textContent = '\\u200b';
            r.insertNode(m);
            rect = m.getBoundingClientRect();
            const p = m.parentNode; m.remove(); if (p) p.normalize();
        }
        return G.add(new DOMRect(rect.left, rect.top, 0, rect.height));
    }";
}

fn el(node: &Node) -> u32 {
    AsRef::<JsValue>::as_ref(node).raw()
}

fn str_abi(s: &str) -> (usize, usize) {
    (s.as_ptr() as usize, s.len())
}

/// The chips as JSON: `[{label, bg, fg, px, r}]`, in display order.
fn chips_json(doc: &Doc) -> String {
    fn esc(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }
    let items: Vec<String> = doc
        .chips()
        .map(|(_, o)| {
            let opt = |c: &Option<runtime_shared::Color>| c.as_ref().map_or("null".to_owned(), |c| esc(&c.0));
            format!(
                "{{\"label\":{},\"bg\":{},\"fg\":{},\"px\":{},\"r\":{}}}",
                esc(&o.label),
                opt(&o.style.background),
                opt(&o.style.color),
                css::css_num(o.style.padding_x),
                css::css_num(o.style.radius)
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

pub(crate) struct WebNative {
    node: Node,
}

impl NativeEditor for WebNative {
    fn render(&self, doc: &Doc, selection: (usize, usize)) {
        let display = doc.display();
        let chips = chips_json(doc);
        let (dp, dl) = str_abi(&display);
        let (cp, cl) = str_abi(&chips);
        // Placing a selection in an unfocused element would steal focus in
        // some engines; only a focused editor gets its caret back.
        unsafe { js_rte_render(el(&self.node), dp, dl, cp, cl, selection.0 as u32, selection.1 as u32, 1) };
    }
    fn selection(&self) -> Option<(usize, usize)> {
        let v = unsafe { js_rte_selection(el(&self.node)) };
        if v < 0.0 {
            return None;
        }
        let a = (v / 4294967296.0).floor();
        Some((a as usize, (v - a * 4294967296.0) as usize))
    }
    fn set_selection(&self, start: usize, end: usize) {
        unsafe { js_rte_select(el(&self.node), start as u32, end as u32) };
    }
    fn insert_text(&self, text: &str) {
        let (p, l) = str_abi(text);
        unsafe { js_rte_insert(el(&self.node), p, l) };
    }
    fn focus(&self) {
        unsafe { js_rte_focus(el(&self.node)) };
    }
    fn blur(&self) {
        unsafe { js_rte_blur(el(&self.node)) };
    }
    fn select_all(&self) {
        unsafe { js_rte_select_all(el(&self.node)) };
    }
    fn caret_rect(&self) -> Option<ViewportRect> {
        let idx = unsafe { js_rte_caret_rect(el(&self.node)) };
        if idx == 0 || idx == 1 {
            return None;
        }
        let r: web_glue::dom::DomRect = unsafe { JsValue::from_raw(idx) }.unchecked_into();
        Some(ViewportRect { x: r.x() as f32, y: r.y() as f32, width: r.width() as f32, height: r.height() as f32 })
    }
}

/// Mount the `contenteditable` editor.
pub(crate) fn mount(
    cx: &mut runtime_scene::MountCx<'_, WebBackend>,
    prim: &Rc<crate::RichTextEditorPrim>,
    _children: Vec<runtime_scene::Element>,
) -> Node {
    use runtime_vocabulary::caps::DocumentOps;
    let backend = cx.backend().clone();
    let node = backend.borrow_mut().create_element("div");
    let initial = prim.value.peek();
    let engine = Engine::with_mode(
        initial.clone(),
        prim.objects.compute(&initial),
        crate::engine::Callbacks {
            on_change: flushing1(prim.on_change.clone()),
            on_selection_change: prim.on_selection_change.clone().map(flushing1),
            on_object_press: prim.on_object_press.clone().map(flushing1),
        },
        prim.markdown,
    );
    let owner: &JsValue = AsRef::<JsValue>::as_ref(&node);
    let weak = Rc::downgrade(&engine);
    let on_change = {
        let w = weak.clone();
        Closure::new(move |v: JsValue| {
            if let (Some(e), Some(s)) = (w.upgrade(), v.as_string()) {
                e.native_changed(&s);
            }
        })
        .into_owned_by(owner)
    };
    let on_select = {
        let w = weak.clone();
        Closure::new_with_args(move |args: &[JsValue]| {
            if let Some(e) = w.upgrade() {
                let n = |i: usize| args.get(i).and_then(JsValue::as_f64).unwrap_or(0.0) as usize;
                e.native_selection_changed(n(0), n(1));
            }
            JsValue::undefined()
        })
        .into_owned_by(owner)
    };
    let on_press = {
        let w = weak.clone();
        Closure::new(move |v: JsValue| {
            if let (Some(e), Some(unit)) = (w.upgrade(), v.as_f64()) {
                e.object_pressed(unit as usize);
            }
        })
        .into_owned_by(owner)
    };
    let on_key = {
        // Copy and cut are the `copy` / `cut` events here, so the author's
        // handler is the whole of it.
        // Copy and cut are also the `copy` / `cut` events here; the undo
        // keys go to the editor's history (see `crate::editor_keys`).
        let handler: KeyDownHandler = crate::editor_keys(prim.on_key_down.clone(), weak.clone());
        Closure::new_with_args(move |args: &[JsValue]| {
            let Some(ke) = args.first().and_then(|v| v.clone().dyn_into::<web_glue::dom::KeyboardEvent>().ok()) else {
                return JsValue::from_bool(false);
            };
            let n = |i: usize| args.get(i).and_then(JsValue::as_f64).unwrap_or(0.0) as usize;
            let ev = KeyEvent {
                key: ke.key(),
                shift: ke.shift_key(),
                ctrl: ke.ctrl_key(),
                alt: ke.alt_key(),
                meta: ke.meta_key(),
                selection_start: n(1),
                selection_end: n(2),
            };
            JsValue::from_bool(handler(&ev) == KeyOutcome::PreventDefault)
        })
        .into_owned_by(owner)
    };
    let on_copy = {
        let w: Weak<Engine> = weak.clone();
        Closure::new_with_args(move |args: &[JsValue]| {
            let n = |i: usize| args.get(i).and_then(JsValue::as_f64).unwrap_or(0.0) as usize;
            let text = w.upgrade().map(|e| e.copy_text(n(0)..n(1))).unwrap_or_default();
            JsValue::from_str(&text)
        })
        .into_owned_by(owner)
    };
    let on_history = {
        let w = weak.clone();
        Closure::new(move |v: JsValue| {
            if let Some(e) = w.upgrade() {
                if v.as_bool().unwrap_or(false) {
                    e.redo();
                } else {
                    e.undo();
                }
            }
        })
        .into_owned_by(owner)
    };
    let placeholder = prim.placeholder.clone().unwrap_or_default();
    let (pp, pl) = str_abi(&placeholder);
    unsafe {
        js_rte_mount(
            el(&node),
            on_change.raw(),
            on_select.raw(),
            on_press.raw(),
            on_key.raw(),
            on_copy.raw(),
            on_history.raw(),
            pp,
            pl,
            prim.min_rows.unwrap_or(0),
        )
    };
    let native = Rc::new(WebNative { node: node.clone() });
    native.render(&engine.doc(), (0, 0));
    engine.attach(native);
    crate::bind_source(&engine, prim);
    crate::fill_history(&engine, prim);
    crate::fill_formatting(&engine, prim);
    if let Some(fill) = prim.ref_fill.borrow_mut().take() {
        fill(engine.handle());
    }
    if let Some(style) = prim.style.borrow_mut().take() {
        runtime_vocabulary::style_attach::attach_style(&backend, &node, style);
    }
    // The engine lives as long as the element: the closures above hold it
    // weakly, and `bind_source`'s effect owns it for the mount's scope.
    node
}

/// A callback run from a DOM event schedules a flush, as backend-web's own
/// event callbacks do.
fn flushing1<A: 'static>(f: Rc<dyn Fn(A)>) -> Rc<dyn Fn(A)> {
    Rc::new(move |a| {
        f(a);
        backend_web::newcore::schedule_flush();
    })
}
