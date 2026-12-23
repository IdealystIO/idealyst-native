//! ASCII frame compositor. Walks the laid-out node tree and writes
//! into a 2D grid of [`Cell`]s. The host turns the grid into ANSI-
//! escaped bytes and dumps it to stdout.

use runtime_shared::color::Rgba;
use runtime_shared::{BorderStyle, GradientKind, Length, RadialExtent};

use crate::node::{NodeData, NodeKind, ResolvedGradient};
use crate::TerminalBackend;

/// Resolve `Length::Px` / `Length::Percent` / `Length::Auto` against
/// `basis` (the node's laid-out size on the matching axis). Used to
/// realise static `transform: [translate(...)]` whose percent values
/// reference the node's OWN size.
pub(crate) fn resolve_length_against(l: &Length, basis: f32) -> f32 {
    match l {
        Length::Px(v) => *v,
        Length::Percent(v) => basis * v / 100.0,
        // `Full` describes a corner radius, not a layout length — nothing to
        // resolve against a linear basis.
        // Viewport units arrive resolved to `Px` (`runtime_vocabulary::viewport_units`).
        Length::Auto | Length::Full | Length::FitContent | Length::Vw(_) | Length::Vh(_) | Length::Vmin(_) | Length::Vmax(_) | Length::Dvh(_) | Length::Svh(_) | Length::Lvh(_) => 0.0,
    }
}

/// One terminal cell. `glyph` is the visible char; `fg` / `bg` are
/// optional foreground / background colors (None = terminal default).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Cell {
    pub glyph: char,
    pub fg: Option<Rgba>,
    pub bg: Option<Rgba>,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            glyph: ' ',
            fg: None,
            bg: None,
        }
    }
}

/// Row-major 2D grid of cells. `cells[row * cols + col]`.
/// Inclusive-min, exclusive-max cell rectangle. Used by `paint_node`
/// to clip writes inside scroll views — every cell-write helper
/// consults the active rect (passed down the paint recursion) and
/// drops writes outside it. `None` means "no clip" (the default
/// outside any scroll view's subtree).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ClipRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl ClipRect {
    pub(crate) fn contains(&self, col: i32, row: i32) -> bool {
        col >= self.x0 && col < self.x1 && row >= self.y0 && row < self.y1
    }

    /// Intersect with `other`. Returns the tightest enclosing
    /// clip — used when entering a nested scroll view.
    pub(crate) fn intersect(&self, other: ClipRect) -> ClipRect {
        ClipRect {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }
}

pub struct Grid {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<Cell>,
}

impl Grid {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); cols as usize * rows as usize],
        }
    }

    pub fn cell_mut(&mut self, col: u16, row: u16) -> Option<&mut Cell> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        let idx = row as usize * self.cols as usize + col as usize;
        self.cells.get_mut(idx)
    }

    pub fn cell(&self, col: u16, row: u16) -> Option<&Cell> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        let idx = row as usize * self.cols as usize + col as usize;
        self.cells.get(idx)
    }
}

impl TerminalBackend {
    /// Run flex layout and compose the result into a fresh
    /// [`Grid`]. Called by the host once per frame.
    pub fn render_to_grid(&mut self) -> Grid {
        let (cols, rows) = self.viewport;
        let (cw, ch) = self.cell_size;
        let mut grid = Grid::new(cols, rows);

        let Some(root_id) = self.find_root() else { return grid };
        let root_layout = match self.nodes.get(&root_id) {
            Some(d) => d.layout,
            None => return grid,
        };
        // Taffy operates in layout px. Tell it the viewport is the
        // cell count multiplied by the per-cell px factor, then we'll
        // divide frame coords by the same factor at paint time to
        // land back in cells.
        self.layout.compute(root_layout, cols as f32 * cw, rows as f32 * ch);

        self.paint_node(root_id, 0.0, 0.0, 1.0, None, None, &mut grid);
        // Work that waited for this pass (`LifecycleOps::after_next_layout_pass`:
        // an anchor scroll, a navigator's scroll restore) reads the frames
        // just computed. It re-enters the backend, which the host holds
        // borrowed for this call, so it runs on the next microtask (the
        // host loop's scheduler tick, before the next frame composes).
        if runtime_shared::after_layout::has_queued() {
            runtime_shared::scheduling::schedule_microtask(runtime_shared::after_layout::run_queued);
        }
        grid
    }

    /// Where `data` sits, as `(x, y, width, height)` in cells, given its
    /// parent's origin in cells and its enclosing scroll view: the laid-out
    /// frame plus static and animated translate, plus a sticky node's pin
    /// (the subtree moves with it, as in CSS). The paint walk and
    /// [`absolute_frame_px`](Self::absolute_frame_px) both place nodes
    /// with it, so an anchor is measured where it is painted. The hit walks
    /// add the same sticky shift.
    pub(crate) fn place(
        &self,
        data: &NodeData,
        parent_x: f32,
        parent_y: f32,
        scroll: Option<crate::scroll::EnclosingScroll>,
    ) -> (f32, f32, f32, f32) {
        let frame = self.layout.frame_of(data.layout);
        let (cw, ch) = self.cell_size;
        // Static `transform: [translate(...)]` resolves against the
        // node's own laid-out size (`Length::Percent` semantics).
        // The animation-driven translate composes additively on top.
        let static_tx = data
            .static_translate_x
            .as_ref()
            .map(|l| resolve_length_against(l, frame.width))
            .unwrap_or(0.0);
        let static_ty = data
            .static_translate_y
            .as_ref()
            .map(|l| resolve_length_against(l, frame.height))
            .unwrap_or(0.0);
        let total_tx = data.translate_x + static_tx;
        let total_ty = data.translate_y + static_ty;
        // Frame + translate go from layout px to cells.
        let (pin_x, pin_y) = self.sticky_shift(data, scroll);
        let x = parent_x + (frame.x + total_tx) / cw + pin_x;
        let y = parent_y + (frame.y + total_ty) / ch + pin_y;
        (x, y, frame.width / cw, frame.height / ch)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_node(
        &self,
        id: u32,
        parent_x: f32,
        parent_y: f32,
        parent_opacity: f32,
        clip: Option<ClipRect>,
        scroll: Option<crate::scroll::EnclosingScroll>,
        grid: &mut Grid,
    ) {
        let Some(data) = self.nodes.get(&id) else { return };
        // `display: none`: layout zeroed the subtree; paint none of it
        // (a zero-size cell box can still carry a border or overflow).
        if data.style.as_ref().is_some_and(|s| s.is_display_none()) {
            return;
        }
        // Effective opacity composes multiplicatively down the tree —
        // a vignette wrapper at `opacity: 0.0` hides every band
        // beneath it without each band needing its own zero.
        // `animated_opacity` wins over the static slot when present
        // (mirrors `animated_bg` vs `bg`).
        let own_opacity = data.animated_opacity.unwrap_or(data.opacity);
        let effective_opacity = parent_opacity * own_opacity;
        if effective_opacity <= 0.0 {
            return;
        }
        let (cw, ch) = self.cell_size;
        let (x, y, w, h) = self.place(data, parent_x, parent_y, scroll);
        // Inline `cell_size` into a local alias the rest of the
        // method can keep referencing — used for gradient sampling
        // which has to operate in layout-px space to keep radial
        // shapes round despite the cell aspect ratio.
        let _ = cw;
        let _ = ch;
        if w <= 0.0 || h <= 0.0 {
            return;
        }

        // Animated bg/fg override the static style colors when set.
        let effective_bg = data.animated_bg.or(data.bg);
        let effective_fg = data.animated_fg.or(data.fg);

        // 1. Paint the background. A `background_gradient` wins over
        //    `background` — same precedence as iOS / web. Gradient
        //    sampling reads in layout-px space so radial shapes
        //    stay circular even when the cell aspect ratio (~2:1
        //    height-to-width) would otherwise squash them.
        if let Some(gradient) = data.gradient.as_ref() {
            paint_gradient(grid, x, y, w, h, effective_opacity, gradient, (cw, ch), clip);
        } else if let Some(mut bg) = effective_bg {
            bg.a = ((bg.a as f32) * effective_opacity).round() as u8;
            if bg.a > 0 {
                paint_rect_bg(grid, x, y, w, h, bg, clip);
            }
        }

        // 2. Paint a 1-cell border if the style declares any non-zero
        // border width. We collapse all four sides into one simple
        // box-drawing border for the ASCII medium — finer per-side
        // control isn't useful at character resolution.
        if border_requested(data) {
            let mut color = effective_fg.unwrap_or(Rgba::new(180, 180, 180, 255));
            color.a = ((color.a as f32) * effective_opacity).round() as u8;
            let style = data
                .style
                .as_ref()
                .and_then(|s| s.border_style)
                .unwrap_or_default();
            paint_border(grid, x, y, w, h, color, effective_bg, clip, style);
        }

        // 3. Paint content. Views and Pressables don't carry content
        // directly — only their children do.
        match data.kind {
            NodeKind::Text | NodeKind::Button => {
                let mut fg = effective_fg.unwrap_or(default_fg(data));
                fg.a = ((fg.a as f32) * effective_opacity).round() as u8;
                paint_text(grid, &data.content, x, y, w, h, fg, effective_bg, clip, line_limit(data));
            }
            NodeKind::Toggle => {
                let fg = effective_fg.unwrap_or(Rgba::new(220, 220, 220, 255));
                let on_color = Rgba::new(127, 232, 214, 255);
                let glyph = if data.toggle_value { '●' } else { ' ' };
                let label = format!("[{}{}{}]", ' ', glyph, ' ');
                let color = if data.toggle_value { on_color } else { fg };
                paint_text(grid, &label, x, y, w, h, color, effective_bg, clip, None);
            }
            NodeKind::TextInput => {
                let focused = self.focused_id == Some(id);
                let fg = effective_fg.unwrap_or(Rgba::new(220, 220, 220, 255));
                let placeholder_fg = Rgba::new(110, 116, 134, 255);
                let cursor_color = Rgba::new(255, 210, 139, 255);
                if let Some(input) = data.input.as_ref() {
                    // Choose what to display.
                    let (display, color, is_placeholder) = if input.value.is_empty()
                    {
                        (
                            input.placeholder.clone().unwrap_or_default(),
                            placeholder_fg,
                            true,
                        )
                    } else if input.secure {
                        // Password masking: render one `•` per char so
                        // the typed value is never displayed.
                        (
                            "\u{2022}".repeat(input.value.chars().count()),
                            fg,
                            false,
                        )
                    } else {
                        (input.value.clone(), fg, false)
                    };
                    paint_text(grid, &display, x, y, w, h, color, effective_bg, clip, None);
                    // Cursor. Only draw when focused. We always paint
                    // it at `cursor` cells from the left edge — for
                    // inputs longer than the visible width this is a
                    // simplification: a real implementation would
                    // scroll. The intrinsic-size we set on creation
                    // means most demo cases stay on-screen.
                    if focused {
                        let cursor_col = (x + input.cursor as f32).floor() as i32;
                        let cursor_row = y.floor() as i32;
                        if clip.map(|c| c.contains(cursor_col, cursor_row)).unwrap_or(true) {
                            if let (Ok(c), Ok(r)) =
                                (u16::try_from(cursor_col), u16::try_from(cursor_row))
                            {
                                if let Some(cell) = grid.cell_mut(c, r) {
                                    // Cursor cell: swap bg for cursor color
                                    // and recolor the glyph on top.
                                    cell.bg = Some(cursor_color);
                                    // If we drew over a placeholder, blank
                                    // the glyph so the cursor sits on an
                                    // empty cell. Otherwise keep the glyph
                                    // visible (caret-on-char style).
                                    if is_placeholder {
                                        cell.glyph = ' ';
                                    }
                                    // Force the glyph's fg to readable
                                    // contrast against the warm cursor.
                                    cell.fg = Some(Rgba::new(10, 12, 17, 255));
                                }
                            }
                        }
                    }
                }
            }
            NodeKind::ActivityIndicator => {
                // Braille spinner — 10-step cycle. `anim_phase` is
                // bumped once per rAF tick, so the loop advances at
                // the host's `target_fps`.
                let frames = [
                    '⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏',
                ];
                let idx = (data.anim_phase as usize) % frames.len();
                let mut s = String::new();
                s.push(frames[idx]);
                let fg = effective_fg.unwrap_or(Rgba::new(127, 232, 214, 255));
                // Center horizontally within the node's frame.
                let cx = x + (w - 1.0) / 2.0;
                paint_text(grid, &s, cx.floor(), y, 1.0, 1.0, fg, effective_bg, clip, None);
            }
            NodeKind::View | NodeKind::Pressable | NodeKind::ScrollView => {}
        }

        // 4. Compute the clip + scroll offset passed down to children.
        //
        // The terminal applies `overflow: hidden` semantics by default — children always
        // get clipped to their parent's frame. The other backends
        // honor CSS `overflow: visible` (children can bleed outside
        // the parent's box) because their layered rendering can deal
        // with it; the cell grid can't (a half-visible row of glyphs
        // outside a sidebar reads as broken layout). Authors who
        // genuinely want a child to render outside its parent on
        // terminal can opt in with `position: absolute` on a sibling
        // at the appropriate ancestor level.
        //
        // ScrollViews additionally shift their children by
        // `(-scroll_x, -scroll_y)` so wheeled content slides past
        // the clip.
        let frame_clip = ClipRect {
            x0: x.floor() as i32,
            y0: y.floor() as i32,
            x1: (x + w).ceil() as i32,
            y1: (y + h).ceil() as i32,
        };
        let combined_clip = match clip {
            Some(outer) => outer.intersect(frame_clip),
            None => frame_clip,
        };
        // Snap the parent-coords we pass down to integer cells.
        // Without this, fractional Taffy y/x (common with the
        // framework's px-based layout on cell_size != 1) drifts
        // cumulatively — a Text two levels deep ends up painted
        // at a row offset that varies with whether its grand-
        // parent's y was 8.75 vs 11.0. With per-level flooring,
        // each child's local position is computed against an
        // already-snapped parent origin, so two identical button
        // subtrees render with text in the same row relative to
        // their bg regardless of where they landed in the parent
        // layout.
        let (child_x, child_y) = child_origin(data, x, y);
        let child_clip = Some(combined_clip);

        // 5. Recurse into children. Children paint OVER the parent's
        // background; siblings with higher `z_index` paint over
        // siblings with lower. Tree-insertion order is the
        // tiebreaker (matches every other backend's "siblings later
        // in the tree win when z-index is equal" posture).
        let child_scroll = self.child_scroll_context(data, scroll);
        for cid in self.children_in_z_order(&data.children) {
            self.paint_node(cid, child_x, child_y, effective_opacity, child_clip, child_scroll, grid);
        }

        // 6. ScrollView overlay: a 1-cell scrollbar per scrolling axis
        // whose content overflows (vertical in the trailing column,
        // horizontal in the bottom row — `Both` can paint both). The
        // content extent is the same one `apply_scroll_delta` clamps
        // against, so the thumb matches the actual scrollable range.
        // Painted OVER children and using the OUTER clip so the bar
        // stays visible at the scroll view's edge regardless of child
        // clipping/offset.
        if matches!(data.kind, NodeKind::ScrollView) {
            let (content_w, content_h) = self.scroll_content_cells(data);
            let bar_y = data.scroll_axis.scrolls_y() && content_h > h;
            let bar_x = data.scroll_axis.scrolls_x() && content_w > w;
            // Two bars meet at the bottom-right cell; each track stops
            // short of it so neither overwrites the other's end.
            let corner = bar_x && bar_y;
            if bar_y {
                paint_scrollbar(grid, x, y, w, h, false, data.scroll_y, content_h, corner, combined_clip);
            }
            if bar_x {
                paint_scrollbar(grid, x, y, w, h, true, data.scroll_x, content_w, corner, combined_clip);
            }
        }
    }
}

impl TerminalBackend {
    /// `children` in paint order: ascending effective z
    /// ([`NodeData::effective_z`]), ties in tree order — the shared
    /// [`runtime_shared::style::z_paint_order`] rule. The paint walker
    /// draws in this order; the click and scroll hit-walkers take its
    /// REVERSE, so the sibling painted on top receives the pointer.
    pub(crate) fn children_in_z_order(&self, children: &[u32]) -> Vec<u32> {
        let zs: Vec<f32> = children
            .iter()
            .map(|id| self.nodes.get(id).map(|d| d.effective_z()).unwrap_or(0.0))
            .collect();
        runtime_shared::style::z_paint_order(&zs)
            .into_iter()
            .map(|i| children[i])
            .collect()
    }
}

/// Default foreground color for a text-bearing node when the style
/// didn't set one. Buttons get a brighter shade so they stand out
/// from plain Text by default.
fn default_fg(data: &NodeData) -> Rgba {
    match data.kind {
        NodeKind::Button => Rgba::new(255, 255, 255, 255),
        _ => Rgba::new(220, 220, 220, 255),
    }
}

fn border_requested(data: &NodeData) -> bool {
    let Some(style) = &data.style else { return false };
    let read = |t: &Option<runtime_shared::Tokenized<f32>>| -> f32 {
        t.as_ref().map(|t| *t.value()).unwrap_or(0.0)
    };
    read(&style.border_top_width) > 0.0
        || read(&style.border_right_width) > 0.0
        || read(&style.border_bottom_width) > 0.0
        || read(&style.border_left_width) > 0.0
}

/// The origin, in cells, `data`'s children are placed from when `data`
/// sits at `(x, y)`. Snapped to whole cells per level: without it,
/// fractional Taffy x/y (common with px-based layout on a `cell_size`
/// other than 1) drifts cumulatively, and a text two levels deep lands on
/// a row that depends on whether its grandparent's y was 8.75 or 11.0. A
/// scroll view shifts its children by `(-scroll_x, -scroll_y)` so wheeled
/// content slides past its clip.
pub(crate) fn child_origin(data: &NodeData, x: f32, y: f32) -> (f32, f32) {
    if matches!(data.kind, NodeKind::ScrollView) {
        ((x - data.scroll_x).floor(), (y - data.scroll_y).floor())
    } else {
        (x.floor(), y.floor())
    }
}

/// Per-cell gradient sampler. Reads the node's frame in cells and
/// the active `cell_size` (px-per-cell, per-axis) so radial math
/// runs in layout-px space — that keeps a `Radial { ClosestSide }`
/// disc circular even though the terminal's cells are roughly 2:1
/// taller than wide.
fn paint_gradient(
    grid: &mut Grid,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    opacity: f32,
    gradient: &ResolvedGradient,
    cell_size: (f32, f32),
    clip: Option<ClipRect>,
) {
    let (cw, ch) = cell_size;
    // Frame in layout-px space (matches GradientKind::Radial's
    // `center` and `extent` conventions, which the framework speaks).
    let frame_w_px = w * cw;
    let frame_h_px = h * ch;
    if frame_w_px <= 0.0 || frame_h_px <= 0.0 || gradient.stops.is_empty() {
        return;
    }

    // Build an effective stop array applying any animated overrides.
    // We materialise once before the per-cell loop so the inner loop
    // stays branch-free on the override path.
    let effective_stops: Vec<(f32, Rgba)> = gradient
        .stops
        .iter()
        .zip(gradient.animated_stops.iter())
        .map(|((off, base), ov)| (*off, ov.unwrap_or(*base)))
        .collect();

    let x0 = x.max(0.0).floor() as i32;
    let y0 = y.max(0.0).floor() as i32;
    let x1 = (x + w).ceil() as i32;
    let y1 = (y + h).ceil() as i32;

    match &gradient.kind {
        GradientKind::Radial {
            center,
            radius,
            extent,
        } => {
            let cx_px = center.0 * frame_w_px;
            let cy_px = center.1 * frame_h_px;
            let ref_dist = match extent {
                RadialExtent::ClosestSide => 0.5 * frame_w_px.min(frame_h_px),
                RadialExtent::FarthestCorner => {
                    let dx = cx_px.max(frame_w_px - cx_px);
                    let dy = cy_px.max(frame_h_px - cy_px);
                    (dx * dx + dy * dy).sqrt()
                }
            };
            let max_r = (ref_dist * radius).max(0.001);
            for row in y0..y1 {
                for col in x0..x1 {
                    // Cell center in layout-px, relative to the node's frame.
                    let local_x_px = (col as f32 + 0.5 - x) * cw - cx_px;
                    let local_y_px = (row as f32 + 0.5 - y) * ch - cy_px;
                    let d = (local_x_px * local_x_px + local_y_px * local_y_px).sqrt();
                    let t = (d / max_r).clamp(0.0, 1.0);
                    let color = sample_stops(&effective_stops, t, opacity);
                    write_cell_bg(grid, col, row, color, clip);
                }
            }
        }
        GradientKind::Linear { angle_deg } => {
            // CSS convention: 0° = bottom→top, 90° = left→right,
            // 180° = top→bottom, 270° = right→left.
            let rad = angle_deg.to_radians();
            let dir_x = rad.sin();
            let dir_y = -rad.cos();
            // Project the frame's corners onto the gradient axis to
            // get the axis range (in layout-px).
            let corners_px = [
                (0.0, 0.0),
                (frame_w_px, 0.0),
                (0.0, frame_h_px),
                (frame_w_px, frame_h_px),
            ];
            let projected: Vec<f32> = corners_px
                .iter()
                .map(|(px, py)| px * dir_x + py * dir_y)
                .collect();
            let min_p = projected.iter().copied().fold(f32::INFINITY, f32::min);
            let max_p = projected
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max);
            let range = (max_p - min_p).max(0.001);
            for row in y0..y1 {
                for col in x0..x1 {
                    let local_x_px = (col as f32 + 0.5 - x) * cw;
                    let local_y_px = (row as f32 + 0.5 - y) * ch;
                    let p = local_x_px * dir_x + local_y_px * dir_y;
                    let t = ((p - min_p) / range).clamp(0.0, 1.0);
                    let color = sample_stops(&effective_stops, t, opacity);
                    write_cell_bg(grid, col, row, color, clip);
                }
            }
        }
    }
}

/// Lerp two adjacent stops at parameter `t`. Multiplies the result's
/// alpha by `opacity` so the node-level opacity composes through
/// gradient stops as well as solid fills.
fn sample_stops(stops: &[(f32, Rgba)], t: f32, opacity: f32) -> Rgba {
    // Stops are author-ordered ascending by offset (the framework's
    // contract). Find the bracket.
    let last = stops.len() - 1;
    if t <= stops[0].0 {
        return apply_opacity(stops[0].1, opacity);
    }
    if t >= stops[last].0 {
        return apply_opacity(stops[last].1, opacity);
    }
    for win in stops.windows(2) {
        let (a_off, a_col) = win[0];
        let (b_off, b_col) = win[1];
        if t >= a_off && t <= b_off {
            let span = (b_off - a_off).max(0.0001);
            let u = (t - a_off) / span;
            let blended = Rgba {
                r: lerp_u8(a_col.r, b_col.r, u),
                g: lerp_u8(a_col.g, b_col.g, u),
                b: lerp_u8(a_col.b, b_col.b, u),
                a: lerp_u8(a_col.a, b_col.a, u),
            };
            return apply_opacity(blended, opacity);
        }
    }
    apply_opacity(stops[last].1, opacity)
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let a = a as f32;
    let b = b as f32;
    (a + (b - a) * t).round().clamp(0.0, 255.0) as u8
}

fn apply_opacity(c: Rgba, opacity: f32) -> Rgba {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: ((c.a as f32) * opacity).round().clamp(0.0, 255.0) as u8,
    }
}

/// Write a gradient cell's bg. Skips fully-transparent samples so
/// the underlying paint shows through (vignettes, planet halos).
///
/// When the sample is sufficiently opaque (≥ ~50% alpha), also
/// blank the cell's glyph + fg. This is what makes an "in front"
/// planet actually hide text underneath it — without it, the
/// planet's bg would render but the text glyph would still poke
/// through as a colored character. Below the threshold the glyph
/// stays (halo regions, vignette edges where text should remain
/// legible).
fn write_cell_bg(grid: &mut Grid, col: i32, row: i32, color: Rgba, clip: Option<ClipRect>) {
    if color.a == 0 {
        return;
    }
    if let Some(c) = clip {
        if !c.contains(col, row) {
            return;
        }
    }
    if let (Ok(c), Ok(r)) = (u16::try_from(col), u16::try_from(row)) {
        if let Some(cell) = grid.cell_mut(c, r) {
            // Alpha-composite against whatever's underneath. Cheap
            // sRGB-space blend — perceptually fine for ASCII.
            let prev = cell.bg.unwrap_or(Rgba::BLACK);
            let a = color.a as f32 / 255.0;
            let inv = 1.0 - a;
            cell.bg = Some(Rgba {
                r: (color.r as f32 * a + prev.r as f32 * inv).round() as u8,
                g: (color.g as f32 * a + prev.g as f32 * inv).round() as u8,
                b: (color.b as f32 * a + prev.b as f32 * inv).round() as u8,
                a: 255,
            });
            if color.a >= GLYPH_HIDE_ALPHA {
                cell.glyph = ' ';
                cell.fg = None;
            }
        }
    }
}

/// Alpha threshold above which a solid bg / gradient sample clears
/// the underlying glyph. This is what makes an "in front" sibling
/// (higher z-index) hide text behind it; below the threshold the
/// glyph survives so halos / vignettes / soft overlays remain
/// readable.
const GLYPH_HIDE_ALPHA: u8 = 128;

fn paint_rect_bg(
    grid: &mut Grid,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    bg: Rgba,
    clip: Option<ClipRect>,
) {
    // Snap to whole-cell coverage with `floor(x) + ceil(w)` /
    // `floor(y) + ceil(h)`, matching `paint_text` and the hit-test
    // snap. The earlier `ceil(x+w)` / `ceil(y+h)` form added an
    // extra row/column for fractional positions — e.g. a 32-px
    // (= 2-cell) button at `y=1.75` painted rows 1-3 (three rows of
    // bg) while a button at `y=2.0` painted rows 2-3 (two rows).
    // That's the "buttons inconsistent in height" symptom: any
    // button whose layout landed on a sub-cell boundary grew an
    // extra row of background. Snapping by intrinsic size keeps
    // the bg's footprint at exactly `ceil(h)` rows regardless of
    // fractional y.
    let x0 = x.max(0.0).floor() as i32;
    let y0 = y.max(0.0).floor() as i32;
    let x1 = x.floor() as i32 + w.ceil() as i32;
    let y1 = y.floor() as i32 + h.ceil() as i32;
    for row in y0..y1 {
        for col in x0..x1 {
            if let Some(c) = clip {
                if !c.contains(col, row) {
                    continue;
                }
            }
            if let (Ok(c), Ok(r)) = (u16::try_from(col), u16::try_from(row)) {
                if let Some(cell) = grid.cell_mut(c, r) {
                    cell.bg = Some(bg);
                    if bg.a >= GLYPH_HIDE_ALPHA {
                        cell.glyph = ' ';
                        cell.fg = None;
                    }
                }
            }
        }
    }
}

/// The `(horizontal, vertical)` edge glyphs for a border style.
///
/// A cell is the smallest unit this medium has, so the dash geometry in
/// `runtime_shared::border_dash` (lengths in multiples of the border
/// width) cannot be reproduced; the box-drawing block's own dashed
/// glyphs carry the pattern instead. Dashed takes the DOUBLE-dash pair
/// (`╌` / `╎`, the longest segments Unicode offers) and dotted the
/// QUADRUPLE-dash pair (`┈` / `┊`, the finest — at terminal font sizes
/// its segments read as dots). Using the two ends of the range keeps
/// dashed and dotted distinguishable; the triple-dash pair in between
/// (`┄` / `┆`) is too close to either. Corners stay the ordinary
/// rounded corner glyphs — Unicode has no dashed corners, and a solid
/// corner joining dashed edges is what a browser draws at a corner too.
fn edge_glyphs(style: BorderStyle) -> (char, char) {
    match style {
        BorderStyle::Solid => ('─', '│'),
        BorderStyle::Dashed => ('╌', '╎'),
        BorderStyle::Dotted => ('┈', '┊'),
    }
}

fn paint_border(
    grid: &mut Grid,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fg: Rgba,
    bg: Option<Rgba>,
    clip: Option<ClipRect>,
    style: BorderStyle,
) {
    // Same `floor(x) + ceil(w)` snap as paint_rect_bg / paint_text
    // to keep the border's footprint matched with the bg's.
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = x.floor() as i32 + w.ceil() as i32 - 1;
    let y1 = y.floor() as i32 + h.ceil() as i32 - 1;
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    let put = |grid: &mut Grid, col: i32, row: i32, ch: char| {
        if let Some(c) = clip {
            if !c.contains(col, row) {
                return;
            }
        }
        if let (Ok(c), Ok(r)) = (u16::try_from(col), u16::try_from(row)) {
            if let Some(cell) = grid.cell_mut(c, r) {
                cell.glyph = ch;
                cell.fg = Some(fg);
                if let Some(b) = bg {
                    cell.bg = Some(b);
                }
            }
        }
    };

    let (horizontal, vertical) = edge_glyphs(style);
    // Horizontal edges
    for col in (x0 + 1)..x1 {
        put(grid, col, y0, horizontal);
        put(grid, col, y1, horizontal);
    }
    // Vertical edges
    for row in (y0 + 1)..y1 {
        put(grid, x0, row, vertical);
        put(grid, x1, row, vertical);
    }
    // Corners
    put(grid, x0, y0, '╭');
    put(grid, x1, y0, '╮');
    put(grid, x0, y1, '╰');
    put(grid, x1, y1, '╯');
}

/// Paint one axis's 1-cell scrollbar on the trailing edge of a
/// ScrollView. Vertical (`horizontal = false`) paints in the rightmost
/// column of the frame; horizontal in the bottom row. No-op when
/// content fits the viewport on that axis (nothing to scroll).
/// `reserve_corner` ends the track one cell early, leaving the
/// bottom-right cell to neither bar when both axes paint one.
///
/// Visual: dim track + bright thumb using box-drawing glyphs. The
/// thumb's size and position track the visible fraction of content —
/// a small thumb means most of the content is off-screen; a thumb
/// against the top means the user is at the start.
fn paint_scrollbar(
    grid: &mut Grid,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    horizontal: bool,
    scroll: f32,
    content_extent: f32,
    reserve_corner: bool,
    clip: ClipRect,
) {
    let corner = i32::from(reserve_corner);
    let viewport = if horizontal { w } else { h };
    if viewport < 2.0 || content_extent <= viewport {
        return;
    }
    let track_color = Rgba::new(90, 90, 105, 255);
    let thumb_color = Rgba::new(200, 200, 220, 255);

    if horizontal {
        let track_y = (y + h).floor() as i32 - 1;
        let track_x0 = x.floor() as i32;
        let track_x1 = (x + w).floor() as i32 - corner;
        let track_len = (track_x1 - track_x0).max(1) as f32;
        let thumb_len = ((viewport / content_extent) * track_len).max(1.0).round() as i32;
        let max_scroll = content_extent - viewport;
        let ratio = if max_scroll > 0.0 { scroll / max_scroll } else { 0.0 };
        let thumb_x0 = track_x0
            + (ratio * (track_len - thumb_len as f32)).round() as i32;
        let thumb_x1 = thumb_x0 + thumb_len;
        for col in track_x0..track_x1 {
            let is_thumb = col >= thumb_x0 && col < thumb_x1;
            let (glyph, fg) = if is_thumb {
                ('━', thumb_color)
            } else {
                ('─', track_color)
            };
            write_glyph_clipped(grid, col, track_y, glyph, fg, clip);
        }
    } else {
        let track_x = (x + w).floor() as i32 - 1;
        let track_y0 = y.floor() as i32;
        let track_y1 = (y + h).floor() as i32 - corner;
        let track_len = (track_y1 - track_y0).max(1) as f32;
        let thumb_len = ((viewport / content_extent) * track_len).max(1.0).round() as i32;
        let max_scroll = content_extent - viewport;
        let ratio = if max_scroll > 0.0 { scroll / max_scroll } else { 0.0 };
        let thumb_y0 = track_y0
            + (ratio * (track_len - thumb_len as f32)).round() as i32;
        let thumb_y1 = thumb_y0 + thumb_len;
        for row in track_y0..track_y1 {
            let is_thumb = row >= thumb_y0 && row < thumb_y1;
            let (glyph, fg) = if is_thumb {
                ('┃', thumb_color)
            } else {
                ('│', track_color)
            };
            write_glyph_clipped(grid, track_x, row, glyph, fg, clip);
        }
    }
}

/// Write a single glyph + fg at (col, row), respecting the clip
/// rect and grid bounds. Used by the scrollbar painter. Doesn't
/// touch bg — preserves whatever the child painted underneath,
/// which keeps the scrollbar visually overlaid on the content
/// without painting its own background block.
fn write_glyph_clipped(
    grid: &mut Grid,
    col: i32,
    row: i32,
    glyph: char,
    fg: Rgba,
    clip: ClipRect,
) {
    if !clip.contains(col, row) {
        return;
    }
    if let (Ok(c), Ok(r)) = (u16::try_from(col), u16::try_from(row)) {
        if let Some(cell) = grid.cell_mut(c, r) {
            cell.glyph = glyph;
            cell.fg = Some(fg);
        }
    }
}

/// The text's line limit from its applied style: `StyleRules::max_lines`
/// with `0` normalised to "no limit" (the style contract). Read from the
/// cached style on every paint / measure install, so a restyle that drops
/// `max_lines` restores unlimited wrapping with no extra state to reset.
pub(crate) fn line_limit(data: &NodeData) -> Option<u32> {
    data.style.as_ref().and_then(|s| s.max_lines).filter(|n| *n > 0)
}

/// The ellipsis that ends a truncated line — the same `…` (U+2026) every
/// other backend's tail truncation draws. One terminal cell wide.
pub(crate) const ELLIPSIS: char = '\u{2026}';

/// A one-line text (`max_lines: 1`): every paragraph's words joined by
/// single spaces, the way CSS `white-space: nowrap` collapses newlines —
/// so measure and paint agree on what the one line holds.
pub(crate) fn single_line(content: &str) -> String {
    content.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Fit `line` into `max_cols` cells, ending it with [`ELLIPSIS`] when it
/// is cut. `more_follows` marks the last visible line of a clamped text
/// whose later lines were dropped: it gets the ellipsis even when it
/// fits, as with `-webkit-line-clamp`. Trailing spaces before the
/// ellipsis are trimmed so a cut at a word gap reads `word…`.
pub(crate) fn ellipsize(line: &str, max_cols: usize, more_follows: bool) -> String {
    let len = line.chars().count();
    if !more_follows && len <= max_cols {
        return line.to_string();
    }
    if max_cols == 0 {
        return String::new();
    }
    let keep = if more_follows && len < max_cols { len } else { max_cols - 1 };
    let mut out: String = line.chars().take(keep).collect();
    out.truncate(out.trim_end().len());
    out.push(ELLIPSIS);
    out
}

/// Word-wrap `content` at `max_cols` cells: breaks at whitespace, honors
/// `\n`, hard-breaks a word longer than the line.
fn wrap_lines(content: &str, max_cols: i32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in content.split('\n') {
        let words: Vec<&str> = paragraph.split_whitespace().collect();
        if words.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut line = String::new();
        for word in words {
            let wlen = word.chars().count() as i32;
            if line.is_empty() {
                if wlen > max_cols {
                    // Hard-break a too-long word.
                    let mut start = 0;
                    let chars: Vec<char> = word.chars().collect();
                    while start < chars.len() {
                        let end = (start + max_cols as usize).min(chars.len());
                        lines.push(chars[start..end].iter().collect());
                        start = end;
                    }
                } else {
                    line.push_str(word);
                }
            } else if line.chars().count() as i32 + 1 + wlen > max_cols {
                lines.push(std::mem::take(&mut line));
                line.push_str(word);
            } else {
                line.push(' ');
                line.push_str(word);
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines
}

/// Lay out `content` inside the rect `(x, y, w, h)`, wrapping at
/// whitespace. Honors `\n`. Truncates if more lines than `h` are
/// produced. Writes glyph + fg + bg into the matching cells.
///
/// `max_lines` (already normalised by [`line_limit`]) caps the visible
/// lines and ends the last one with `…` where the text is cut: `1` is a
/// single unwrapped line cut at the box width, `n > 1` wraps and drops
/// the lines past `n`.
fn paint_text(
    grid: &mut Grid,
    content: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fg: Rgba,
    bg: Option<Rgba>,
    clip: Option<ClipRect>,
    max_lines: Option<u32>,
) {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let max_cols = w.floor() as i32;
    let max_rows = h.ceil() as i32;
    if max_cols <= 0 || max_rows <= 0 {
        return;
    }

    let lines = match max_lines {
        Some(1) => vec![ellipsize(&single_line(content), max_cols as usize, false)],
        _ => {
            let mut lines = wrap_lines(content, max_cols);
            if let Some(n) = max_lines.map(|n| n as usize) {
                if lines.len() > n {
                    lines.truncate(n);
                    if let Some(last) = lines.last_mut() {
                        *last = ellipsize(last, max_cols as usize, true);
                    }
                }
            }
            lines
        }
    };

    for (row_idx, line) in lines.iter().take(max_rows as usize).enumerate() {
        let row = y0 + row_idx as i32;
        for (col_idx, ch) in line.chars().take(max_cols as usize).enumerate() {
            let col = x0 + col_idx as i32;
            if let Some(c) = clip {
                if !c.contains(col, row) {
                    continue;
                }
            }
            if let (Ok(c), Ok(r)) = (u16::try_from(col), u16::try_from(row)) {
                if let Some(cell) = grid.cell_mut(c, r) {
                    cell.glyph = ch;
                    cell.fg = Some(fg);
                    if let Some(b) = bg {
                        cell.bg = Some(b);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod border_style_tests {
    use super::*;

    fn painted(style: BorderStyle) -> Grid {
        let mut grid = Grid::new(6, 4);
        paint_border(&mut grid, 0.0, 0.0, 6.0, 4.0, Rgba::new(255, 0, 0, 255), None, None, style);
        grid
    }

    fn glyph(grid: &Grid, col: u16, row: u16) -> char {
        grid.cell(col, row).unwrap().glyph
    }

    /// Every edge cell (corners excluded) and every corner of a 6×4 box.
    fn edges(grid: &Grid) -> (Vec<char>, Vec<char>, [char; 4]) {
        let horizontal = (1..5).flat_map(|c| [glyph(grid, c, 0), glyph(grid, c, 3)]).collect();
        let vertical = (1..3).flat_map(|r| [glyph(grid, 0, r), glyph(grid, 5, r)]).collect();
        let corners = [glyph(grid, 0, 0), glyph(grid, 5, 0), glyph(grid, 0, 3), glyph(grid, 5, 3)];
        (horizontal, vertical, corners)
    }

    #[test]
    fn dashed_border_paints_dashed_box_glyphs() {
        let (h, v, corners) = edges(&painted(BorderStyle::Dashed));
        assert!(h.iter().all(|c| *c == '╌'), "horizontal edges: {h:?}");
        assert!(v.iter().all(|c| *c == '╎'), "vertical edges: {v:?}");
        assert_eq!(corners, ['╭', '╮', '╰', '╯'], "corners stay the ordinary corners");
    }

    #[test]
    fn dotted_border_paints_dotted_box_glyphs() {
        let (h, v, corners) = edges(&painted(BorderStyle::Dotted));
        assert!(h.iter().all(|c| *c == '┈'), "horizontal edges: {h:?}");
        assert!(v.iter().all(|c| *c == '┊'), "vertical edges: {v:?}");
        assert_eq!(corners, ['╭', '╮', '╰', '╯']);
    }

    #[test]
    fn solid_border_is_unchanged() {
        let (h, v, corners) = edges(&painted(BorderStyle::Solid));
        assert!(h.iter().all(|c| *c == '─'), "horizontal edges: {h:?}");
        assert!(v.iter().all(|c| *c == '│'), "vertical edges: {v:?}");
        assert_eq!(corners, ['╭', '╮', '╰', '╯']);
    }
}
