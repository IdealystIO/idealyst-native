//! The backend side of text editing: runs [`crate::text_edit`] commands on
//! a text input's or text area's node, finds the character under a
//! pointer, and builds what a field's `on_key_down` receives.

use std::rc::Rc;

use render_text::Buffer;

use crate::backend_impl::WgpuBackend;
use crate::node::{NodeKind, WgpuNode};
use crate::text_edit::{BufferLines, Command, EditState, Field, Lines, OneLine};

/// What [`WgpuBackend::apply_edit`] did.
pub(crate) struct AppliedEdit {
    /// The field took the command (see [`crate::text_edit::Outcome::handled`]).
    pub handled: bool,
    /// The new value and the `on_change` to report it to, once the
    /// backend is released.
    pub changed: Option<(String, Rc<dyn Fn(String)>)>,
}

/// How tall a laid-out buffer's lines are, top of the first to bottom of
/// the last: what a text area grows to fit, and scrolls once its box
/// stops growing.
pub(crate) fn lines_height(buffer: &Buffer) -> f32 {
    buffer.layout_runs().map(|run| run.line_top + run.line_height).fold(0.0f32, f32::max)
}

/// How far a text area's lines (`lines_h` tall) run past its content box
/// (`room` tall): what it can scroll. Layout rounds each box to whole
/// pixels while a line is fractional (a 16.49 px line gets a 16 px box),
/// so an overflow under half a pixel is that rounding, not text out of
/// view: it counts as 0, or every area that fits would scroll a fraction
/// of a pixel and draw a scrollbar.
pub(crate) fn text_area_overflow(lines_h: f32, room: f32) -> f32 {
    const LAYOUT_ROUNDING: f32 = 0.5;
    let over = lines_h - room;
    if over < LAYOUT_ROUNDING {
        0.0
    } else {
        over
    }
}

impl WgpuBackend {
    /// How far the text area `node`'s lines can scroll up: their height
    /// past the room the field gives them (its content box,
    /// [`crate::renderer::text_field_room`]), as a `<textarea>` held at
    /// its max height scrolls its text. 0 for any other node, and while
    /// the lines fit.
    pub(crate) fn text_area_scroll_max(&self, node: &WgpuNode) -> f32 {
        let data = node.borrow();
        if !matches!(data.kind, NodeKind::TextArea { .. }) {
            return 0.0;
        }
        let room = crate::renderer::text_field_room(&self.layout, data.layout, self.skin.draws_widget_frames()).3;
        let mut text = self.text.borrow_mut();
        text.ensure_shaped(&mut self.font_system.borrow_mut(), data.layout);
        text.buffers.get(&data.layout).map_or(0.0, |e| text_area_overflow(lines_height(&e.buffer), room))
    }

    /// What `node` is as an editable field, or `None` for any other node.
    pub(crate) fn edit_field_of(&self, node: &WgpuNode) -> Option<Field> {
        let mac = self.platform_impl().is_apple();
        match &node.borrow().kind {
            NodeKind::TextInput { secure, .. } => Some(Field { multiline: false, secure: *secure, mac }),
            NodeKind::TextArea { .. } => Some(Field { multiline: true, secure: false, mac }),
            _ => None,
        }
    }

    /// Run `cmd` on the field `node`, storing the edit in the field (see
    /// [`Self::store_text_edit`]). The caller reports
    /// [`AppliedEdit::changed`] after releasing the backend.
    pub(crate) fn apply_edit(&mut self, node: &WgpuNode, cmd: Command) -> AppliedEdit {
        let Some(field) = self.edit_field_of(node) else {
            return AppliedEdit { handled: false, changed: None };
        };
        let layout = node.borrow().layout;
        let clipboard = self.clipboard.clone();
        let (outcome, on_change) = {
            let mut data = node.borrow_mut();
            let (value, on_change, edit) = match &mut data.kind {
                NodeKind::TextInput { value, on_change, edit, .. }
                | NodeKind::TextArea { value, on_change, edit, .. } => (value, on_change.clone(), edit),
                _ => unreachable!("edit_field_of matched a field"),
            };
            let outcome = self.with_field_lines(layout, field, value, |lines| {
                edit.apply(value, cmd, field, lines, &*clipboard)
            });
            (outcome, on_change)
        };
        if outcome.moved || outcome.value.is_some() {
            crate::scheduler::request_redraw();
        }
        let changed = outcome.value.map(|v| {
            // Storing re-sets the field's text; the caret the edit placed
            // stays (`set_text_input_value` with `from_app == false`).
            self.store_text_edit(node, &v);
            (v, on_change)
        });
        AppliedEdit { handled: outcome.handled, changed }
    }

    /// Run an input method's change `f` (an [`EditState::compose`] or
    /// [`EditState::commit`]) on the field `node`, storing the value it
    /// returns. The caller reports [`AppliedEdit::changed`] after
    /// releasing the backend.
    pub(crate) fn apply_composition(
        &mut self,
        node: &WgpuNode,
        f: impl FnOnce(&str, &mut EditState) -> Option<String>,
    ) -> AppliedEdit {
        let (next, on_change) = {
            let mut data = node.borrow_mut();
            let (value, on_change, edit) = match &mut data.kind {
                NodeKind::TextInput { value, on_change, edit, .. }
                | NodeKind::TextArea { value, on_change, edit, .. } => (value, on_change.clone(), edit),
                _ => return AppliedEdit { handled: false, changed: None },
            };
            (f(value, edit), on_change)
        };
        // The caret or the underline moved even when the text did not.
        crate::scheduler::request_redraw();
        let changed = next.map(|v| {
            self.store_text_edit(node, &v);
            (v, on_change)
        });
        AppliedEdit { handled: true, changed }
    }

    /// Run `f` with the lines the caret moves through in a field holding
    /// `value`: a text area's laid-out lines while its buffer shows the
    /// value, else the whole value as one line (an input, a password's
    /// mask, an empty field showing its placeholder).
    fn with_field_lines<R>(&self, layout: runtime_layout::LayoutNode, field: Field, value: &str, f: impl FnOnce(&dyn Lines) -> R) -> R {
        if field.multiline && !value.is_empty() {
            let mut text = self.text.borrow_mut();
            text.ensure_shaped(&mut self.font_system.borrow_mut(), layout);
            if let Some(entry) = text.buffers.get(&layout).filter(|e| e.buffer.text() == value) {
                return f(&BufferLines(&entry.buffer));
            }
        }
        f(&OneLine(value.len()))
    }

    /// The caret index under the absolute point `at` in the field `node`:
    /// where the field's text was last drawn, then the nearest character
    /// edge on the line under the point. The end of the value before the
    /// field has been drawn.
    pub(crate) fn field_index_at(&self, node: &WgpuNode, at: (f32, f32)) -> usize {
        let data = node.borrow();
        let (value, edit, secure) = match &data.kind {
            NodeKind::TextInput { value, edit, secure, .. } => (value, edit, *secure),
            NodeKind::TextArea { value, edit, .. } => (value, edit, false),
            _ => return 0,
        };
        let Some(origin) = edit.drawn_origin.get().filter(|_| !value.is_empty()) else {
            return value.len();
        };
        let mut text = self.text.borrow_mut();
        text.ensure_shaped(&mut self.font_system.borrow_mut(), data.layout);
        let Some(entry) = text.buffers.get(&data.layout) else {
            return value.len();
        };
        let shown = entry.buffer.hit(at.0 - origin.0, at.1 - origin.1);
        if secure {
            // The buffer holds one bullet per character of the value.
            let chars = entry.buffer.text()[..shown].chars().count();
            value.char_indices().nth(chars).map_or(value.len(), |(i, _)| i)
        } else {
            shown.min(value.len())
        }
    }

    /// The caret's viewport rect in the field `node`, where the renderer
    /// last drew its text. `None` before the field's first frame, or for
    /// a node that isn't a field.
    pub(crate) fn field_caret_rect(&self, node: &WgpuNode) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        let data = node.borrow();
        let (value, edit, secure) = match &data.kind {
            NodeKind::TextInput { value, edit, secure, .. } => (value, edit, *secure),
            NodeKind::TextArea { value, edit, .. } => (value, edit, false),
            _ => return None,
        };
        let origin = edit.drawn_origin.get()?;
        let mut text = self.text.borrow_mut();
        text.ensure_shaped(&mut self.font_system.borrow_mut(), data.layout);
        let entry = text.buffers.get(&data.layout)?;
        let ([x, top, height], _) = caret_and_selection(&entry.buffer, value, edit, secure);
        Some(runtime_shared::primitives::portal::ViewportRect { x: origin.0 + x, y: origin.1 + top, width: 0.0, height })
    }

    /// Change `node`'s caret and selection with `f` (a pointer press or
    /// drag, a handle's `select_all`), redrawing when they moved.
    pub(crate) fn update_selection(&self, node: &WgpuNode, f: impl FnOnce(&str, &mut EditState)) {
        let mut data = node.borrow_mut();
        if let NodeKind::TextInput { value, edit, .. } | NodeKind::TextArea { value, edit, .. } = &mut data.kind {
            let before = (edit.anchor, edit.caret);
            f(value, edit);
            edit.clamp_to(value);
            if (edit.anchor, edit.caret) != before {
                crate::scheduler::request_redraw();
            }
        }
    }
}

/// Where a field's caret and selection draw within its text buffer:
/// `buffer` shows `value` (masked for a password, the placeholder when
/// empty). Returns the caret's `[x, top, height]` and the selection's
/// rectangles, in the buffer's coordinates.
pub(crate) fn caret_and_selection(
    buffer: &Buffer,
    value: &str,
    edit: &EditState,
    secure: bool,
) -> ([f32; 3], Vec<[f32; 4]>) {
    if value.is_empty() {
        // The placeholder is showing: the caret waits at its start.
        let height = buffer.layout_runs().next().map_or(buffer.metrics().line_height, |r| r.line_height);
        return ([0.0, 0.0, height], Vec::new());
    }
    let to_buffer = |i| buffer_index(buffer, value, i, secure);
    let caret = buffer.caret_at(to_buffer(edit.caret));
    let range = edit.selection();
    let selection = buffer.selection_rects(to_buffer(range.start)..to_buffer(range.end));
    ([caret.x, caret.top, caret.height], selection)
}

/// The caret at each end of a field's selection, start first, as
/// `[x, line top, line height]` in the buffer's coordinates: where its
/// touch handles stand (`crate::touch_select`).
pub(crate) fn selection_end_carets(buffer: &Buffer, value: &str, edit: &EditState, secure: bool) -> [[f32; 3]; 2] {
    let range = edit.selection();
    [range.start, range.end].map(|i| {
        let c = buffer.caret_at(buffer_index(buffer, value, i, secure));
        [c.x, c.top, c.height]
    })
}

/// The byte in `buffer` that shows byte `i` of `value`. A password's
/// buffer holds a bullet per character: value bytes map through the
/// character count.
fn buffer_index(buffer: &Buffer, value: &str, i: usize, secure: bool) -> usize {
    if secure {
        let chars = value[..i.min(value.len())].chars().count();
        buffer.text().char_indices().nth(chars).map_or(buffer.text().len(), |(b, _)| b)
    } else {
        i.min(buffer.text().len())
    }
}

/// What a field's `on_key_down` receives for a press: the key and its
/// modifiers, where it came from (`source`: the on-screen keyboard or a
/// physical one), and the field's selection in UTF-16 units. `None` when the
/// field has no handler.
pub(crate) fn field_key_event(
    node: &WgpuNode,
    event: &render_api::KeyEvent,
    key_name: String,
    source: runtime_shared::primitives::key::KeySource,
) -> Option<(runtime_shared::primitives::key::KeyDownHandler, runtime_shared::primitives::key::KeyEvent)> {
    let data = node.borrow();
    let (value, edit, handler) = match &data.kind {
        NodeKind::TextInput { value, edit, on_key_down, .. } | NodeKind::TextArea { value, edit, on_key_down, .. } => {
            (value, edit, on_key_down.clone()?)
        }
        _ => return None,
    };
    let range = edit.selection();
    let ev = runtime_shared::primitives::key::KeyEvent {
        key: key_name,
        shift: event.modifiers.shift,
        ctrl: event.modifiers.ctrl,
        alt: event.modifiers.alt,
        meta: event.modifiers.meta,
        selection_start: crate::text_edit::utf16_offset(value, range.start),
        selection_end: crate::text_edit::utf16_offset(value, range.end),
        composing: edit.composing(),
        source,
        ..Default::default()
    };
    Some((handler, ev))
}
