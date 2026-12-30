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
//!
//! In Markdown mode the text arrives in styled pieces: a styled stretch is
//! a `<span data-rte-run>` with its style inline, a block prefix (a bullet,
//! a quote bar) is a non-editable `<span data-rte-atom>` the caret steps
//! over like a chip, and a task box is a chip. A paste with `text/html`
//! goes through [`crate::html::html_to_markdown`].

use std::rc::{Rc, Weak};

use backend_web::WebBackend;
use runtime_shared::primitives::key::{KeyDownHandler, KeyEvent, KeyOutcome};
use runtime_shared::primitives::portal::ViewportRect;
use web_glue::dom::Node;
use web_glue::{Closure, JsCast, JsValue};

use crate::doc::Doc;
use crate::engine::{Engine, NativeEditor};
use crate::markdown::{TextStyle, CODE_BLOCK_TINT_ALPHA, CODE_SCALE, CODE_TINT_ALPHA, HEADING_SCALE, LINK_COLOR, MUTED_ALPHA, QUOTE_ALPHA};

web_glue::import! {
    fn js_rte_mount(el: u32, on_change: u32, on_select: u32, on_press: u32, on_key: u32, on_copy: u32, on_history: u32, on_html: u32, on_focus: u32, pp: usize, pl: usize, lp: usize, ll: usize, min_rows: u32, max_rows: u32) = "(el, onChange, onSelect, onPress, onKey, onCopy, onHistory, onHtml, onFocus, pp, pl, lp, ll, minRows, maxRows) => {
        const e = G.get(el);
        const cb = { change: G.get(onChange), select: G.get(onSelect), press: G.get(onPress), key: G.get(onKey), copy: G.get(onCopy), history: G.get(onHistory), html: onHtml ? G.get(onHtml) : null, focus: G.get(onFocus) };
        e.contentEditable = 'true';
        e.setAttribute('role', 'textbox');
        e.setAttribute('aria-multiline', 'true');
        e.dataset.rte = '';
        const placeholder = pl ? G.str(pp, pl) : '';
        if (placeholder) { e.dataset.placeholder = placeholder; e.setAttribute('aria-placeholder', placeholder); }
        if (ll) e.setAttribute('aria-label', G.str(lp, ll));
        e.style.whiteSpace = 'pre-wrap';
        e.style.overflowWrap = 'break-word';
        e.style.outline = 'none';
        e.style.cursor = 'text';
        if (minRows) e.style.minHeight = 'calc(' + minRows + ' * 1lh)';
        if (maxRows) { e.style.maxHeight = 'calc(' + maxRows + ' * 1lh)'; e.style.overflowY = 'auto'; }
        if (!document.getElementById('idealyst-rte-style')) {
            const s = document.createElement('style');
            s.id = 'idealyst-rte-style';
            s.textContent = '[data-rte][data-empty]::before{content:attr(data-placeholder);color:GrayText;pointer-events:none;position:absolute}';
            document.head.appendChild(s);
        }
        const isChip = (n) => n.nodeType === 1 && n.dataset && n.dataset.rteChip !== undefined;
        const isTail = (n) => n.nodeType === 1 && n.dataset && n.dataset.rteTail !== undefined;
        // A block prefix: shown text the caret steps over, as a chip.
        const isAtom = (n) => n.nodeType === 1 && n.dataset && n.dataset.rteAtom !== undefined;
        // The display text the DOM holds. A <br> or block the browser added
        // reads as a line break, so the text stays right even before the
        // engine redraws it.
        //
        // A <br> with nothing after it is the placeholder the browser keeps
        // in a line it emptied (Backspace over a last line's text), not a
        // line break: the editor's own breaks are `\\n` text. Counted only
        // once text follows it.
        const serialize = () => {
            let out = '', brs = 0;
            const flush = () => { out += '\\n'.repeat(brs); brs = 0; };
            const walk = (n) => {
                for (const c of n.childNodes) {
                    if (c.nodeType === 3) { if (c.data.length) { flush(); out += c.data; } }
                    else if (isChip(c)) { flush(); out += '\\uFFFC'; }
                    else if (isAtom(c)) { flush(); out += c.textContent; }
                    else if (isTail(c)) {}
                    else if (c.nodeName === 'BR') brs += 1;
                    else {
                        const block = c.nodeName === 'DIV' || c.nodeName === 'P';
                        if (block) flush();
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
                if (isAtom(n)) { count += n.textContent.length; return; }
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
            if (isAtom(n)) return n.textContent.length;
            if (isTail(n)) return 0;
            let s = 0; for (const c of n.childNodes) s += lengthOf(c); return s;
        };
        // Display offset -> DOM point. Descends into styled runs; a point
        // inside a chip or an atom (which hold no caret) goes after it.
        const pointOf = (target) => {
            let left = target;
            const walk = (n) => {
                for (let i = 0; i < n.childNodes.length; i++) {
                    const c = n.childNodes[i];
                    if (c.nodeType === 3) {
                        // Just after a break that ends the text node, the
                        // caret goes before the next node (the tail <br>
                        // at the end): the end of the text node is also
                        // the end of the line above, and WebKit takes it
                        // as that.
                        if (left === c.data.length && left && c.data.endsWith('\\n') && c.nextSibling) return [n, i + 1];
                        if (left <= c.data.length) return [c, left];
                        left -= c.data.length;
                        continue;
                    }
                    if (isTail(c)) { if (left === 0) return [n, i]; continue; }
                    if (isChip(c) || isAtom(c) || c.nodeName === 'BR') {
                        if (left === 0) return [n, i];
                        const len = lengthOf(c);
                        if (left < len) return [n, i + 1];
                        left -= len;
                        continue;
                    }
                    const r = walk(c);
                    if (r) return r;
                }
                return null;
            };
            return walk(e) || [e, e.childNodes.length];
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
        // An editable box shows an empty last line, and takes the caret
        // there, only after a <br>. The redraw puts one at the end of text
        // that ends in a line break; an edit must too, since the editor
        // redraws only when the look changes: Enter at the end of the text
        // left the caret on the line above, and the next words with it.
        // The browser's placeholder <br> at the end (see `serialize`) does
        // the same job, so it becomes the tail rather than gaining a second
        // one, and goes once the line it held has text again.
        const tail = () => {
            const lc = e.lastChild, text = serialize();
            const br = !!lc && lc.nodeName === 'BR';
            if (text.endsWith('\\n') || !text.length) {
                if (br) lc.dataset.rteTail = '';
                else {
                    const t = document.createElement('br');
                    t.dataset.rteTail = '';
                    e.appendChild(t);
                }
            } else if (br) lc.remove();
        };
        const changed = () => { tail(); empty(); cb.change(serialize()); };
        // Replace the selection with `text` in the DOM and report it.
        //
        // The caret is placed only once the tail exists. WebKit moves a
        // caret it is given to the nearest place a line shows, and after a
        // break at the end of the text no line shows until the tail <br>
        // is there: Safari put the caret back before the break, and the
        // next words joined the line above.
        const insert = (text) => {
            const s = window.getSelection();
            if (!s || !s.rangeCount) return;
            const r = s.getRangeAt(0);
            const sel = selection();
            if (!sel) return;
            r.deleteContents();
            if (text.length) r.insertNode(document.createTextNode(text));
            e.normalize();
            tail();
            const at = sel[0] + text.length;
            select(at, at);
            empty();
            cb.change(serialize());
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
        // What a paste inserts: Markdown made from its HTML when the editor
        // is in Markdown mode and the clipboard has some, else its text.
        const pasted = (dt) => {
            if (!dt) return '';
            const html = cb.html ? dt.getData('text/html') : '';
            if (html) return cb.html(html);
            return (dt.getData('text/plain') || '').replace(/\\r\\n?/g, '\\n');
        };
        e.addEventListener('beforeinput', (ev) => {
            const t = ev.inputType;
            if (t === 'insertParagraph' || t === 'insertLineBreak') { ev.preventDefault(); insert('\\n'); }
            else if (t === 'insertFromPaste' || t === 'insertFromDrop' || t === 'insertFromPasteAsQuotation') {
                ev.preventDefault();
                if (t !== 'insertFromDrop') insert(pasted(ev.dataTransfer));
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
            insert(pasted(ev.clipboardData));
        });
        e.addEventListener('focus', () => cb.focus(true));
        e.addEventListener('blur', () => cb.focus(false));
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

    // `pieces`: `[{t, css}]` text (styled when `css`), `{atom, css}` a
    // block prefix, `{chip: {label, bg, fg, px, r}}` a chip, in display
    // order; together they spell the display text.
    fn js_rte_render(el: u32, pp: usize, pl: usize, a: u32, b: u32, focused_only: u32) = "(el, pp, pl, a, b, focusedOnly) => {
        const e = G.get(el);
        const pieces = JSON.parse(G.str(pp, pl));
        const frag = document.createDocumentFragment();
        let last = '';
        for (const p of pieces) {
            if (p.chip) {
                const c = p.chip;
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
                last = '\\uFFFC';
            } else if (p.atom !== undefined) {
                const s = document.createElement('span');
                s.contentEditable = 'false';
                s.dataset.rteAtom = '';
                s.textContent = p.atom;
                s.style.userSelect = 'none';
                if (p.css) s.style.cssText += p.css;
                frag.appendChild(s);
                last = p.atom;
            } else if (p.css) {
                const s = document.createElement('span');
                s.dataset.rteRun = '';
                s.style.cssText = p.css;
                s.textContent = p.t;
                frag.appendChild(s);
                last = p.t;
            } else {
                frag.appendChild(document.createTextNode(p.t));
                last = p.t;
            }
        }
        // An editable box shows an empty last line only after a <br>.
        if (last.endsWith('\\n') || pieces.length === 0) {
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

/// The CSS a stretch of Markdown takes. Colors are custom properties with
/// defaults, so an app's stylesheet can set `--rte-link` and friends.
fn style_css(st: &TextStyle) -> String {
    let mut css = String::new();
    let num = css::css_num;
    let mono = format!("font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:{}em;", num(CODE_SCALE));
    if st.heading > 0 {
        let size = HEADING_SCALE.get(st.heading as usize - 1).copied().unwrap_or(1.0);
        css.push_str(&format!("font-size:{}em;font-weight:700;line-height:1.3;", num(size)));
    }
    if st.bold {
        css.push_str("font-weight:700;");
    }
    if st.italic {
        css.push_str("font-style:italic;");
    }
    let mut deco = Vec::new();
    if st.link {
        css.push_str(&format!("color:var(--rte-link,{LINK_COLOR});"));
        deco.push("underline");
    }
    if st.strike {
        deco.push("line-through");
    }
    if !deco.is_empty() {
        css.push_str(&format!("text-decoration:{};", deco.join(" ")));
    }
    if st.code {
        css.push_str(&mono);
        css.push_str(&format!("background:var(--rte-code-bg,rgba(127,127,127,{}));border-radius:3px;", num(CODE_TINT_ALPHA)));
    }
    if st.code_block {
        css.push_str(&mono);
        css.push_str(&format!("background:var(--rte-code-block-bg,rgba(127,127,127,{}));", num(CODE_BLOCK_TINT_ALPHA)));
    }
    if st.muted {
        css.push_str(&format!("opacity:{};", num(MUTED_ALPHA)));
    } else if st.quote {
        css.push_str(&format!("opacity:{};", num(QUOTE_ALPHA)));
    }
    css
}

/// The display text in pieces, as `js_rte_render` builds it (see there).
fn pieces_json(doc: &Doc) -> String {
    let units = doc.display_units();
    let len = units.len();
    let chips: std::collections::BTreeMap<usize, crate::doc::ChipView> = doc.chips().collect();
    let atoms = doc.prefix_units();
    let runs = doc.runs();
    let mut cuts = std::collections::BTreeSet::from([0, len]);
    for (r, _) in runs {
        cuts.insert(r.start);
        cuts.insert(r.end);
    }
    for r in &atoms {
        cuts.insert(r.start);
        cuts.insert(r.end);
    }
    for at in chips.keys() {
        cuts.insert(*at);
        cuts.insert(at + 1);
    }
    let cuts: Vec<usize> = cuts.into_iter().filter(|c| *c <= len).collect();
    let mut items = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a == b {
            continue;
        }
        if let Some(c) = chips.get(&a) {
            let opt = |c: &Option<runtime_shared::Color>| c.as_ref().map_or("null".to_owned(), |c| esc(&c.0));
            items.push(format!(
                "{{\"chip\":{{\"label\":{},\"bg\":{},\"fg\":{},\"px\":{},\"r\":{}}}}}",
                esc(&c.label),
                opt(&c.style.background),
                opt(&c.style.color),
                css::css_num(c.style.padding_x),
                css::css_num(c.style.radius)
            ));
            continue;
        }
        let text = esc(&String::from_utf16_lossy(&units[a..b]));
        let style = runs.iter().find(|(r, _)| r.start <= a && b <= r.end).map(|(_, st)| style_css(st)).unwrap_or_default();
        let css = if style.is_empty() { "null".to_owned() } else { esc(&style) };
        if atoms.iter().any(|r| r.start <= a && b <= r.end) {
            items.push(format!("{{\"atom\":{text},\"css\":{css}}}"));
        } else {
            items.push(format!("{{\"t\":{text},\"css\":{css}}}"));
        }
    }
    format!("[{}]", items.join(","))
}

pub(crate) struct WebNative {
    node: Node,
}

impl NativeEditor for WebNative {
    fn render(&self, doc: &Doc, selection: (usize, usize)) {
        let pieces = pieces_json(doc);
        let (pp, pl) = str_abi(&pieces);
        // Placing a selection in an unfocused element would steal focus in
        // some engines; only a focused editor gets its caret back.
        unsafe { js_rte_render(el(&self.node), pp, pl, selection.0 as u32, selection.1 as u32, 1) };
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
                // `keyCode` 229: an IME-processed key, which Safari sends
                // for the Enter that ends a composition with
                // `isComposing` already false.
                composing: ke.is_composing() || ke.key_code() == 229,
                source: runtime_shared::primitives::key::KeySource::Keyboard,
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
    // Markdown mode turns a pasted page's HTML into Markdown.
    let on_html = prim.markdown.then(|| {
        Closure::new_with_args(move |args: &[JsValue]| {
            let html = args.first().and_then(JsValue::as_string).unwrap_or_default();
            JsValue::from_str(&crate::html::html_to_markdown(&html))
        })
        .into_owned_by(owner)
    });
    let on_focus = {
        let f = crate::text_entry_focus(weak.clone(), prim.on_focus_change.clone().map(flushing1));
        Closure::new(move |v: JsValue| f(v.as_bool().unwrap_or(false)))
        .into_owned_by(owner)
    };
    let placeholder = prim.placeholder.clone().unwrap_or_default();
    let (pp, pl) = str_abi(&placeholder);
    let label = prim.a11y_label.clone().unwrap_or_default();
    let (lp, ll) = str_abi(&label);
    unsafe {
        js_rte_mount(
            el(&node),
            on_change.raw(),
            on_select.raw(),
            on_press.raw(),
            on_key.raw(),
            on_copy.raw(),
            on_history.raw(),
            on_html.as_ref().map_or(0, |c| c.raw()),
            on_focus.raw(),
            pp,
            pl,
            lp,
            ll,
            prim.min_rows.unwrap_or(0),
            prim.max_rows.unwrap_or(0),
        )
    };
    let native = Rc::new(WebNative { node: node.clone() });
    native.render(&engine.doc(), (0, 0));
    engine.attach(native);
    crate::bind_source(&engine, prim);
    crate::fill_history(&engine, prim);
    crate::fill_formatting(&engine, prim);
    if let Some(style) = prim.style.borrow_mut().take() {
        runtime_vocabulary::style_attach::attach_style(&backend, &node, style);
    }
    if prim.autofocus {
        engine.handle().focus();
    }
    if let Some(fill) = prim.ref_fill.borrow_mut().take() {
        fill(engine.handle());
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

// Browser tests (wasm32 only). Run with plain cargo through the repo's
// runner (`.cargo/config.toml`), not wasm-pack:
//   cargo test -p rich-text --target wasm32-unknown-unknown --lib
// with CHROMEDRIVER / SAFARIDRIVER set, or NO_HEADLESS=1 and a browser
// opened on WASM_BINDGEN_TEST_ADDRESS.
#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use runtime_vocabulary::glue::IntoElement;
    use wasm_bindgen_test::*;

    use super::str_abi;

    wasm_bindgen_test_configure!(run_in_browser);

    web_glue::import! {
        fn js_test_mount_point() = "() => { document.getElementById('app')?.remove(); \
            const d = document.createElement('div'); d.id = 'app'; document.body.appendChild(d); }";
        // Focus the editor with the caret at the end of its text.
        fn js_test_caret_at_end() = "() => { const e = document.querySelector('[data-rte]'); e.focus(); \
            const r = document.createRange(); r.selectNodeContents(e); r.collapse(false); \
            const s = getSelection(); s.removeAllRanges(); s.addRange(r); }";
        // What Enter does: the browser's `beforeinput`, which the editor
        // handles itself.
        fn js_test_enter() = "() => { document.querySelector('[data-rte]').dispatchEvent(new InputEvent('beforeinput', \
            { inputType: 'insertParagraph', cancelable: true, bubbles: true })); }";
        // Typing, as the browser does it: at the caret, where the browser
        // places it.
        fn js_test_type(p: usize, l: usize) = "(p, l) => { document.execCommand('insertText', false, G.str(p, l)); }";
        fn js_test_backspace() = "() => { document.execCommand('delete', false); }";
        fn js_test_select_after_break() = "() => { document.querySelector('[data-rte]').__rte.select(6, 6); }";
        // 1 when the caret sits right before the editor's tail <br>.
        fn js_test_caret_before_tail() -> u32 = "() => { const e = document.querySelector('[data-rte]'); \
            const s = getSelection(); if (!s.rangeCount) return 0; const r = s.getRangeAt(0); \
            const n = r.startContainer === e ? e.childNodes[r.startOffset] : null; \
            return r.collapsed && n && n.nodeName === 'BR' && n.dataset.rteTail !== undefined ? 1 : 0; }";
    }

    fn type_text(s: &str) {
        let (p, l) = str_abi(s);
        unsafe { js_test_type(p, l) };
    }

    /// #2921: in Safari, Enter at the end of the text left the caret before
    /// the new break ("after", Enter, "paused" gave `afterpaused\n`). The
    /// editor set the caret after the break before the tail `<br>` existed,
    /// and at the end of the text with no line after it, WebKit moved the
    /// caret back to the line above. The caret is now set once the tail is
    /// there, before the `<br>`: the one point that is on the new line in
    /// every engine. (wasm-bindgen-test drives Safari through safaridriver,
    /// which this check does not need: it fails in any browser when the
    /// caret is left at the end of the text node instead.)
    #[wasm_bindgen_test]
    fn regression_safari_enter_at_the_end_sets_the_caret_on_the_tail_line() {
        unsafe { js_test_mount_point() };
        backend_web::newcore::start_in("#app", crate::register, move || {
            let src = runtime_world::signal(String::new());
            crate::rich_text_editor(src, move |v| src.set(v)).markdown().into_element()
        });
        unsafe { js_test_caret_at_end() };
        type_text("after");
        unsafe { js_test_enter() };
        assert_eq!(unsafe { js_test_caret_before_tail() }, 1, "the caret is on the line the tail <br> holds");
        // The point the editor computes for "just after the break" (what
        // `insert` and every redraw place): Chrome's live selection lands
        // before the tail by itself, so this is what tells the two apart
        // outside WebKit.
        unsafe { js_test_select_after_break() };
        assert_eq!(unsafe { js_test_caret_before_tail() }, 1, "the editor places offset 6 on the tail line");
    }

    /// LumiTask #429: Enter at the end of the text inserted the line break,
    /// but with no line after it to hold the caret, the browser put the
    /// caret back before it and the next words joined the line above —
    /// "after", Enter, "paused" gave `afterpaused\n`. The editor now keeps
    /// a trailing `<br>` after every edit that ends the text in a break.
    #[wasm_bindgen_test]
    fn regression_enter_at_the_end_puts_the_caret_on_the_new_line() {
        unsafe { js_test_mount_point() };
        let value: Rc<RefCell<String>> = Rc::default();
        let seen = value.clone();
        backend_web::newcore::start_in("#app", crate::register, move || {
            let seen = seen.clone();
            let src = runtime_world::signal(String::new());
            crate::rich_text_editor(src, move |v| {
                *seen.borrow_mut() = v.clone();
                src.set(v);
            })
            .markdown()
            .into_element()
        });
        unsafe { js_test_caret_at_end() };
        for word in ["after", "paused", "third", "fourth"] {
            type_text(word);
            unsafe { js_test_enter() };
        }
        type_text("end");
        assert_eq!(*value.borrow(), "after\npaused\nthird\nfourth\nend");
        // Emptying the last line leaves the browser's placeholder <br> in
        // it, which is not a line break: typing again ends the text there.
        for _ in 0.."end".len() {
            unsafe { js_test_backspace() };
        }
        type_text("fin");
        assert_eq!(*value.borrow(), "after\npaused\nthird\nfourth\nfin");
    }
}
