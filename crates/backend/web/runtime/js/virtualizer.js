// Virtualizer — JS-side scroll handler + visible-range diff for the
// web backend's `virtualizer` primitive. Owns the scroll listener
// so the wasm→JS boundary is crossed only when items
// enter/leave the visible window, not on every scroll tick.
//
// The web backend's `create_virtualizer` evaluates this shim on first
// use, then constructs an instance and hands it the Rust callbacks as
// web-glue closures.
//
// # Lanes / grid
//
// The engine is lane-based. A *list* is one lane: each item owns a
// full cross-axis line. A *grid* is N lanes: item `i` lands in lane
// `i % L` of grid-row `i / L`. Range math runs over grid-rows (a
// prefix-sum of per-row main-axis extents), then expands the visible
// grid-rows to the item indices `[rowStart*L, (rowEnd+1)*L)`. The
// list path is exactly the grid path with `L === 1`, so there is no
// separate code path and no list-vs-grid branch in the hot loop.
//
// # Scroll anchoring
//
// Rows are absolutely positioned and `refresh()` rewrites their offsets,
// which turns off the browser's own `overflow-anchor`. So `refresh()`
// anchors by hand: before it recomputes the offsets it records the
// first mounted row in view (by key) and how far its grid-row sits from
// the viewport's leading edge, and afterwards it scrolls so that row
// sits there again. A row above the viewport that is measured, grows or
// shrinks, or rows inserted or removed above it, then leave what is on
// screen where it was, and a list at its end stays at its end when rows
// above it change. Content added below, or a row in view that grows,
// still moves what follows it: the anchor is the first row in view.
//
// # End anchoring (`ListAnchor::End`)
//
// `configureAnchor(true, …)` makes the list a chat: it follows the rules
// of `runtime_shared::primitives::virtualizer_anchor` (the canonical,
// tested copy; this file mirrors them in JS because the scroll math runs
// here). The list keeps `_endAnchor`, the reader's place as last settled:
// pinned (within `AT_END_TOLERANCE` of the end), or else the rows in
// view, each with the distance from its trailing edge to the viewport's.
// It is recaptured after every settle and on every scroll event, and
// restored after every geometry change: `refresh()` (data, measurement)
// and a container resize (a keyboard opening). Pinned restores to the
// new end; otherwise the last row in view keeps its distance from the
// viewport's trailing edge, so what the reader sees holds while pages
// are prepended above or items arrive below. A scroll event only
// recaptures, never restores: the reader's own scrolling is never
// fought. The list starts pinned, so the first fill opens at the end.
// Content shorter than the viewport is pushed to the end by a leading
// margin on the spacer (`_applyEndPad`), which adds no scroll range.
//
// After `scrollToIndex`, the row it put at the leading edge is held there
// instead (`_hold`, rule 6, either mode) until the reader scrolls: the rows
// the jump brings in measure next, and keeping the last row in view still
// through that would move the row the author asked for. A scroll event at
// the offset the list itself left the held row at is the list's own.
// `holdLeading(key)` holds a row the same way where it already is (rule 7,
// `AnchorDriver::hold_in_place`): an expanded row grows downward. In an
// end-anchored list that hold also ends when a change settles the list at
// its end with a new content extent (`_releaseHoldAtEnd`), re-pinning it.
//
// # Corrections while the reader is scrolling: the slack
//
// Both anchors keep the reader's place by moving the viewport, and on iOS
// WebKit (and Chrome on Android) any `scrollTop` write stops a fling dead.
// Rows are measured as they scroll in, so a fling toward rows whose
// estimate was off would stop at the first one. While the reader is in
// motion (a touch is down, or a touch or wheel gesture's scrolling has not
// gone quiet), a correction moves the CONTENT instead: the difference goes
// into `_slack`, part of the spacer's leading margin (`_lead()`), so every
// row below the change keeps its place on screen and `scrollTop` is not
// touched. When the reader stops (`scrollend`, or `IDLE_MS` without a
// scroll event), `_settle()` folds the slack back with one write, which
// nothing on screen shows. The slack's band (blank space above row 0, or
// rows pushed above 0 when it is negative) must never reach the viewport,
// so the list settles early once the reader is within a viewport of it:
// at the top of the content, where a fling ends anyway. Offsets the list
// reports (`scrollOffset`, `onScroll`, the edge observers) subtract the
// slack, so they read the same as on every backend mid-fling.
//
// Scroll coordinates do not change in this mode: `scrollTop` still counts
// from index 0, as `scroll_offset` / `on_scroll` report on every backend.
// (`flex-direction: column-reverse` would anchor natively but makes
// `scrollTop` 0 at the end and negative above it.)
//
// `onStartReached` / `onAtEnd` (either mode) are sampled after each
// settle and on each scroll event with `EndReach` / `AtEndWatch`'s rules.
//
// A measured row is measured in a microtask after it mounts, queued
// behind the backend's class and text flushes, so it is in place at its
// real size before the frame paints. The ResizeObserver on each row
// catches later changes (an image loading, a font arriving).
//
// `lanesFixed` (a column count, 1 = list) and `lanesMinCross` (a
// responsive minimum lane size, CSS `auto-fill`-style) are mutually
// exclusive; the Rust side sets exactly one. `mainSpacing` is the gap
// between grid-rows along the scroll axis, `crossSpacing` the gap
// between lanes.
//
// Type sketch (JSDoc — keeps editor type-aware without a TS build):
//
// /**
//  * @typedef {Object} VirtualizerCallbacks
//  * @property {() => number} itemCount
//  * @property {(idx: number) => number} itemKey
//  * @property {(idx: number) => number} itemSize  Main-axis extent.
//  * @property {(idx: number) => [Element, number]} mountItem
//  *   Returns [DOM node, scopeId]. Scope id is opaque to JS.
//  * @property {(scopeId: number) => void} releaseItem
//  * @property {(scopeId: number, size: number) => void} setMeasuredSize
//  *   Backend->framework: notify a measured size change.
//  * @property {boolean} measureSizes
//  * @property {(idx: number) => boolean} [itemChanged]
//  *   Whether the live row showing the key now at `idx` was rendered
//  *   from a different item (key survived, content changed). Absent
//  *   when the data has no change detection — every survivor is kept.
//  * @property {(x: number, y: number) => void} [onScroll]
//  *   Author scroll observer. Absent unless `.on_scroll(..)` was set;
//  *   the scroll handler skips the wasm crossing when it is.
//  * @property {number} overscan
//  * @property {boolean} horizontal
//  * @property {number} [lanesFixed]   Fixed lane count (>=1).
//  * @property {number} [lanesMinCross] Responsive min lane cross size.
//  * @property {number} [mainSpacing]
//  * @property {number} [crossSpacing]
//  */

(function () {
    if (typeof window === 'undefined') return;
    if (window.__idealystVirtualizer) return; // idempotent inject

    // `runtime_shared::primitives::virtualizer_anchor::AT_END_TOLERANCE`:
    // device-pixel rounding and a settling rubber band land a fraction
    // of a pixel off the end.
    const AT_END_TOLERANCE = 2.0;

    // How long scrolling must stay quiet after a touch or wheel gesture
    // before the list counts the reader as stopped and settles its slack,
    // where `scrollend` doesn't arrive first. Momentum scrolling fires a
    // scroll event every frame, so this only elapses once it has ended.
    const IDLE_MS = 150;

    class Virtualizer {
        /**
         * @param {HTMLElement} container — the outer scroller
         * @param {Object} cb — callbacks bundle (see typedef above)
         */
        constructor(container, cb) {
            this.container = container;
            this.cb = cb;
            this.horizontal = !!cb.horizontal;
            this.mainSpacing = +cb.mainSpacing || 0;
            this.crossSpacing = +cb.crossSpacing || 0;
            // Lane config: exactly one of the two is meaningful.
            this.lanesFixed = cb.lanesFixed != null ? Math.max(1, cb.lanesFixed | 0) : null;
            this.lanesMinCross = cb.lanesMinCross != null ? +cb.lanesMinCross : null;
            // Resolved at layout time from the container cross extent.
            this.lanes = this.lanesFixed || 1;

            // Outer scroller (the container) holds an inner spacer
            // sized to the total content extent so the scrollbar is
            // accurate. Mounted items absolute-positioned within.
            container.style.overflow = this.horizontal ? 'auto hidden' : 'hidden auto';
            container.style.position = container.style.position || 'relative';

            this.spacer = document.createElement('div');
            this.spacer.style.position = 'relative';
            this.spacer.style.width = this.horizontal ? '0px' : '100%';
            this.spacer.style.height = this.horizontal ? '100%' : '0px';
            // The container might be a flex parent (the framework's
            // default class sets `display: flex; flex-direction: column`
            // on every styled view). Flex children won't honor an
            // explicit main-axis size if `flex-shrink` is the default
            // 1 — the spacer would collapse to fit the viewport
            // instead of forcing a scrollable extent. Pin shrink to 0
            // and basis to auto so the spacer's explicit width/height
            // wins.
            this.spacer.style.flexShrink = '0';
            this.spacer.style.flexBasis = 'auto';
            container.appendChild(this.spacer);

            /** @type {Map<number, {node: Element, scopeId: number, idx: number, key: number, size: number, observer?: ResizeObserver}>} */
            this.mountedByIdx = new Map();
            /** @type {Map<number, number>} Map key -> mountedByIdx idx, for keyed-diff preservation. */
            this.keyToIdx = new Map();

            this.lastStart = -1;
            this.lastEnd = -1;
            this.totalSize = 0;
            // Measured rows mounted since the last measuring microtask.
            this._unmeasured = [];
            this._measureQueued = false;
            // prefixRow[r] = main-axis offset of grid-row r (cumulative
            // row extents + inter-row spacing). Length = rowCount + 1.
            this.prefixRow = [0];
            this.rowCount = 0;
            // Resolved cross-axis extent per lane, set in refresh().
            this.laneCross = 0;
            // End anchoring + edge observers (`configureAnchor`).
            this.endMode = false;
            this._endAnchor = null;
            this._endPad = 0;
            // `setContentInset` (`ContentInset`): empty scroll range
            // before row 0 (in the spacer's leading margin, with the end
            // pad) and after the last row (in the spacer's own extent).
            this._insetStart = 0;
            this._insetEnd = 0;
            this._onStartReached = null;
            this._startThreshold = 0;
            this._startArmed = true;
            this._onAtEnd = null;
            this._lastAtEnd = null;
            // See "Corrections while the reader is scrolling". `_slack` is
            // part of `_lead()`; `_touching` is a touch down, `_gesture` a
            // touch or wheel gesture whose scrolling hasn't gone quiet.
            this._slack = 0;
            this._touching = false;
            this._gesture = false;
            this._idleTimer = null;
            // `AnchorDriver::hold_row`: the row a `scrollToIndex` put at the
            // leading edge, `{ key, offset, at, content }` (its start's
            // distance from the viewport's leading edge, the scroll offset
            // the list last left it at, and for `holdLeading` in an
            // end-anchored list the content extent at the last settle, else
            // null), held there until the reader scrolls.
            this._hold = null;

            // Store the scroll handler as a named property so
            // `release()` can detach it. An anonymous arrow would
            // be impossible to removeEventListener.
            this._scrollHandler = () => {
                if (this._released) return;
                // A scroll to anywhere but where the list itself left the
                // held row is the reader's: it releases the row.
                if (this._hold && Math.abs(this._scrollMain() - this._hold.at) >= 0.5) this._hold = null;
                if (this._gesture) this._armIdle();
                this._settleNearEdge();
                this.update();
                // The reader's own scroll moves the anchor; it never
                // restores it (rule 5).
                if (this.endMode) this._endAnchor = this._captureEndAnchor();
                this._sampleEdges();
                // Report the offset AFTER the range diff, so an author
                // handler that reads back geometry (a sticky header
                // measuring the list, a "load more" checking the tail)
                // observes the window this scroll produced rather than
                // the previous one. `onScroll` is absent unless the
                // author asked for it — the guard keeps the common
                // case free of a wasm-boundary crossing per frame,
                // which is the whole reason this class owns the
                // listener.
                if (this.cb.onScroll) {
                    const [x, y] = this.scrollOffset();
                    this.cb.onScroll(x, y);
                }
            };
            container.addEventListener('scroll', this._scrollHandler, { passive: true });
            // The reader's input, which tells a fling (keep the slack) from
            // a programmatic scroll (write as usual).
            this._touchStart = () => {
                this._touching = true;
                this._gesture = true;
            };
            this._touchEnd = () => {
                this._touching = false;
                this._armIdle();
            };
            this._wheel = () => {
                this._gesture = true;
                this._armIdle();
            };
            this._scrollEnd = () => {
                if (!this._touching) this._onIdle();
            };
            container.addEventListener('touchstart', this._touchStart, { passive: true });
            container.addEventListener('touchend', this._touchEnd, { passive: true });
            container.addEventListener('touchcancel', this._touchEnd, { passive: true });
            container.addEventListener('wheel', this._wheel, { passive: true });
            container.addEventListener('scrollend', this._scrollEnd, { passive: true });
            // Also re-update on container resize so viewport changes
            // trigger a re-window. A resize can also change the
            // resolved lane count (AutoFit) or lane width — if so we
            // need a full `refresh()`, not just a range `update()`.
            if (typeof ResizeObserver !== 'undefined') {
                this._containerObserver = new ResizeObserver(() => {
                    if (this._released) return;
                    if (this.endMode) {
                        // The viewport changed (a keyboard, a window
                        // resize): restore the place captured before it.
                        this.refresh();
                        return;
                    }
                    const prevLanes = this.lanes;
                    const prevCross = this.laneCross;
                    if (this._resolveLanes() !== prevLanes) {
                        this.refresh();
                    } else if (Math.abs(this.laneCross - prevCross) > 0.5) {
                        // Lane count steady but each lane's width moved
                        // (container resized): reposition without a full
                        // remount by re-running the range pass.
                        this.update();
                    } else {
                        this.update();
                    }
                });
                this._containerObserver.observe(container);
            }
            this._released = false;

            // Defer the initial mount pass to a microtask: the Rust
            // side that constructed us still holds a `borrow_mut` on
            // the WebBackend RefCell. If we mount synchronously here,
            // `mountItem()` would re-enter the same RefCell from a
            // different call chain and trigger a "RefCell already
            // borrowed" panic.
            queueMicrotask(() => {
                if (this._released) return;
                this.refresh();
            });
        }

        /**
         * The cross-axis extent the lanes share (perpendicular to
         * scroll): the container's content box. `clientWidth/Height`
         * include padding, and the spacer the rows sit in does not.
         */
        _crossExtent() {
            const cs = getComputedStyle(this.container);
            const client = this.horizontal ? this.container.clientHeight : this.container.clientWidth;
            const before = this.horizontal ? cs.paddingTop : cs.paddingLeft;
            const after = this.horizontal ? cs.paddingBottom : cs.paddingRight;
            return Math.max(0, client - (parseFloat(before) || 0) - (parseFloat(after) || 0));
        }

        /**
         * Resolve the concrete lane count + per-lane cross extent from
         * the container's current cross size. Returns the lane count
         * (also stored on `this.lanes`); updates `this.laneCross`.
         */
        _resolveLanes() {
            const cross = this._crossExtent();
            let lanes;
            if (this.lanesFixed != null) {
                lanes = this.lanesFixed;
            } else if (this.lanesMinCross != null && this.lanesMinCross > 0 && cross > 0) {
                // Largest N with N*min + (N-1)*gap <= cross.
                lanes = Math.floor((cross + this.crossSpacing) / (this.lanesMinCross + this.crossSpacing));
                lanes = Math.max(1, lanes);
            } else {
                lanes = 1;
            }
            this.lanes = lanes;
            // Per-lane cross extent: divide the remaining space after
            // inter-lane gaps. Guard a zero/unknown container.
            this.laneCross = lanes > 0 && cross > 0
                ? (cross - (lanes - 1) * this.crossSpacing) / lanes
                : 0;
            return lanes;
        }

        /** Main-axis extent of grid-row `r` = max item size across its lanes. */
        _rowExtent(r, n) {
            const L = this.lanes;
            let ext = 0;
            for (let lane = 0; lane < L; lane++) {
                const idx = r * L + lane;
                if (idx >= n) break;
                const s = this.cb.itemSize(idx);
                if (s > ext) ext = s;
            }
            return ext;
        }

        _scrollMain() {
            return this.horizontal ? this.container.scrollLeft : this.container.scrollTop;
        }

        _setScrollMain(v) {
            if (this.horizontal) {
                this.container.scrollLeft = v;
            } else {
                this.container.scrollTop = v;
            }
        }

        /** Whether the reader is touching the list or a touch or wheel
         *  gesture's scrolling is still running. */
        _inMotion() {
            return this._touching || this._gesture;
        }

        /** Keep the place by scrolling to `target` (the `_scrollMain()`
         *  frame). In motion, and inside the scroll range, the content
         *  moves instead (into the slack); see "Corrections while the
         *  reader is scrolling". */
        _correctTo(target) {
            const current = this._scrollMain();
            if (Math.abs(target - current) < 0.5) return;
            const max = Math.max(0, this._contentMain() - this._viewportMain());
            if (this._inMotion() && target >= 0 && target <= max) {
                this._slack += current - target;
                this._placeSpacer();
                this._settleNearEdge();
                return;
            }
            this._setScrollMain(Math.min(max, Math.max(0, target)));
        }

        /** Fold the slack back: drop it from the leading margin and scroll
         *  by the same amount, so nothing on screen moves. */
        _settle() {
            if (this._slack === 0) return;
            const current = this._scrollMain();
            const slack = this._slack;
            this._slack = 0;
            this._placeSpacer();
            this._setScrollMain(current - slack);
            if (this.endMode) this._endAnchor = this._captureEndAnchor();
        }

        /** Settle at once when the slack's band (blank space above row 0,
         *  or rows pushed above 0) is within a viewport of coming into
         *  view. */
        _settleNearEdge() {
            if (this._slack === 0) return;
            if (this._scrollMain() < Math.max(this._slack, 0) + this._viewportMain()) this._settle();
        }

        _armIdle() {
            if (this._idleTimer !== null) clearTimeout(this._idleTimer);
            this._idleTimer = setTimeout(() => this._onIdle(), IDLE_MS);
        }

        /** The reader stopped: the gesture is over and its slack settles. */
        _onIdle() {
            if (this._idleTimer !== null) clearTimeout(this._idleTimer);
            this._idleTimer = null;
            if (this._released || this._touching) return;
            this._gesture = false;
            this._settle();
        }

        /** `VirtualizerHandle::scroll_offset`: `[x, y]` as every backend
         *  reports it, the slack left out. */
        scrollOffset() {
            const x = this.container.scrollLeft;
            const y = this.container.scrollTop;
            return this.horizontal ? [x - this._slack, y] : [x, y - this._slack];
        }

        /** `VirtualizerHandle::scroll_to`: settle, then write. */
        scrollTo(x, y) {
            if (this._released) return;
            this._settle();
            this.container.scrollLeft = x;
            this.container.scrollTop = y;
        }

        /**
         * The mounted rows in view, first row first, each as its key and
         * the offset of its grid-row from the viewport's leading edge.
         * Read against the CURRENT `prefixRow` and entry indices, i.e.
         * where the rows sit on screen now. Several, not one, so a
         * data change that removes the first can fall back to the next.
         */
        _captureAnchor() {
            if (this.mountedByIdx.size === 0 || this.rowCount === 0) return null;
            const scroll = this._scrollMain();
            const viewport = this.horizontal ? this.container.clientWidth : this.container.clientHeight;
            const L = this.lanes;
            const inView = [];
            for (const [idx, entry] of this.mountedByIdx) {
                const row = (idx / L) | 0;
                if (row >= this.rowCount) continue;
                const start = this.prefixRow[row] + this._lead();
                if (this.prefixRow[row + 1] + this._lead() <= scroll || start >= scroll + viewport) continue;
                inView.push({ idx, key: entry.key, offset: start - scroll });
            }
            if (inView.length === 0) return null;
            inView.sort((a, b) => a.idx - b.idx);
            return inView;
        }

        /** Scroll so the first anchor row whose key survived sits where
         *  `_captureAnchor` found it. Needs the new `prefixRow`,
         *  `keyToIdx` and spacer extent. */
        _restoreAnchor(anchor) {
            if (!anchor) return;
            for (const a of anchor) {
                const idx = this.keyToIdx.get(a.key);
                if (idx === undefined) continue;
                const row = (idx / this.lanes) | 0;
                this._correctTo((this.prefixRow[row] || 0) + this._lead() - a.offset);
                return;
            }
        }

        /** `AnchorDriver::restore_target`'s hold: scroll the held row back
         *  to its place. False (and the hold dropped) when there is none or
         *  its row is gone; the caller then restores as usual. */
        _restoreHeld() {
            const h = this._hold;
            if (!h) return false;
            const idx = this.keyToIdx.get(h.key);
            if (idx === undefined) {
                this._hold = null;
                return false;
            }
            const row = (idx / this.lanes) | 0;
            this._correctTo((this.prefixRow[row] || 0) + this._lead() - h.offset);
            h.at = this._scrollMain();
            return true;
        }

        /** Recompute lanes + prefix sums + spacer extent + visible range
         *  from scratch, keeping the first row in view where it was (see
         *  "Scroll anchoring" above), or a row `scrollToIndex` holds. */
        refresh() {
            if (this._released) return;
            const anchor = this.endMode ? null : this._captureAnchor();
            if (this.endMode) this._freshenEndAnchor();
            this._resolveLanes();
            const L = this.lanes;
            const n = this.cb.itemCount();
            this.rowCount = L > 0 ? Math.ceil(n / L) : 0;

            // Prefix-sum over grid-rows. prefixRow[r+1] = prefixRow[r]
            // + rowExtent(r) + mainSpacing. Trailing spacing is trimmed
            // from the total content extent below.
            this.prefixRow = new Array(this.rowCount + 1);
            this.prefixRow[0] = 0;
            for (let r = 0; r < this.rowCount; r++) {
                this.prefixRow[r + 1] = this.prefixRow[r] + this._rowExtent(r, n) + this.mainSpacing;
            }
            this.totalSize = this.rowCount > 0
                ? this.prefixRow[this.rowCount] - this.mainSpacing
                : 0;
            this._sizeSpacer();
            if (this.endMode) this._applyEndPad();

            // Rebuild keyToIdx from current data.
            this.keyToIdx.clear();
            for (let i = 0; i < n; i++) {
                this.keyToIdx.set(this.cb.itemKey(i), i);
            }
            if (this._restoreHeld()) {
                // Held: the row the author jumped to stays put.
            } else if (this.endMode) {
                this._restoreEndAnchor(this._endAnchor);
            } else {
                this._restoreAnchor(anchor);
            }

            // Reconcile mounted set against the new data in two
            // passes. Phase 1: unmount any entry whose key is gone
            // (the underlying item was removed) — this is the only
            // place that drops DOM + per-item Rust scopes.
            for (const [oldIdx, entry] of this.mountedByIdx) {
                if (!this.keyToIdx.has(entry.key)) {
                    this._unmountEntry(oldIdx);
                }
            }
            // Phase 1b (FRAMEWORK-NOTES #50): a survivor whose key is
            // unchanged but whose ITEM changed is stale — its content is
            // whatever `mountItem` built from the old item. Unmount it
            // here; the `update()` below remounts its new index fresh
            // (it is still in range). A survivor whose item is equal is
            // left alone — same DOM node, so focus, scroll position and
            // row-local state survive unrelated edits. Without
            // `itemChanged` (raw builder, no `T: PartialEq`) every
            // survivor is kept, the pre-#50 behavior.
            if (this.cb.itemChanged) {
                for (const [oldIdx, entry] of Array.from(this.mountedByIdx.entries())) {
                    const newIdx = this.keyToIdx.get(entry.key);
                    if (newIdx !== undefined && this.cb.itemChanged(newIdx)) {
                        this._unmountEntry(oldIdx);
                    }
                }
            }
            // Phase 2: re-key every survivor by its NEW idx. Two
            // groups:
            //   - newIdx === entry.idx → item stayed in place; keep
            //     the existing map entry untouched.
            //   - newIdx !== entry.idx → item moved (reorder); we
            //     need to move it to a new map slot AND update its
            //     `entry.idx` field so subsequent `update()` calls
            //     position it correctly.
            //
            // Snapshot first so we can iterate while mutating the
            // map. `entries()` returns a live iterator on Map, but
            // we'd be deleting + inserting under the same iteration.
            const snapshot = Array.from(this.mountedByIdx.entries());
            const moved = [];
            for (const [oldIdx, entry] of snapshot) {
                const newIdx = this.keyToIdx.get(entry.key);
                if (newIdx === undefined) {
                    // Already unmounted in phase 1. Nothing to do.
                    continue;
                }
                if (newIdx !== oldIdx) {
                    this.mountedByIdx.delete(oldIdx);
                    moved.push({ entry, newIdx });
                }
            }
            for (const { entry, newIdx } of moved) {
                entry.idx = newIdx;
                this.mountedByIdx.set(newIdx, entry);
            }
            for (const { entry } of moved) {
                this._placeInRowOrder(entry);
            }
            // A known size can move under a surviving row. Measured rows
            // own theirs: `_mountIndex`'s observer keeps it.
            if (!this.cb.measureSizes) {
                for (const [idx, entry] of this.mountedByIdx) {
                    entry.size = this.cb.itemSize(idx);
                }
            }
            this.lastStart = -1;
            this.lastEnd = -1;
            this.update();
            if (this.endMode) this._endAnchor = this._captureEndAnchor();
            this._releaseHoldAtEnd();
            this._sampleEdges();
        }

        /** `VirtualizerHandle::hold_leading` (`AnchorDriver::hold_in_place`):
         *  hold the row showing `key` where it is now, until the reader
         *  scrolls. Nothing when the key is unknown or the list has no
         *  viewport yet. */
        holdLeading(key) {
            if (this._released) return;
            const idx = this.keyToIdx.get(key);
            if (idx === undefined || this._viewportMain() <= 0) return;
            const row = (idx / (this.lanes || 1)) | 0;
            const at = this._scrollMain();
            this._hold = {
                key,
                offset: (this.prefixRow[row] || 0) + this._lead() - at,
                at,
                content: this.endMode ? this._contentMain() : null,
            };
        }

        /** Rule 7's end, after a settle: a `holdLeading` hold in an
         *  end-anchored list ends when the content extent changed since the
         *  last settle and the list sits at its end; the capture before
         *  this already pinned it. */
        _releaseHoldAtEnd() {
            const h = this._hold;
            if (!h || h.content === null) return;
            const content = this._contentMain();
            if (Math.abs(content - h.content) >= 0.5 && this._isAtEnd()) {
                this._hold = null;
            } else {
                h.content = content;
            }
        }

        // ----- End anchoring (see "End anchoring" above) -----------------

        /** Viewport extent along the main axis (the scrollport). */
        _viewportMain() {
            return this.horizontal ? this.container.clientWidth : this.container.clientHeight;
        }

        /** Scrollable content extent along the main axis, as the DOM
         *  measures it (spacer, leading pad and container padding). */
        _contentMain() {
            return this.horizontal ? this.container.scrollWidth : this.container.scrollHeight;
        }

        /** `virtualizer_anchor::is_at_end`, in DOM scroll coordinates. */
        _isAtEnd() {
            const max = Math.max(0, this._contentMain() - this._viewportMain());
            return max - this._scrollMain() <= AT_END_TOLERANCE;
        }

        /** Rule 4: push short content to the end with a leading margin on
         *  the spacer. The margin fills exactly the gap, so it adds no
         *  scroll range. */
        _applyEndPad() {
            const cs = getComputedStyle(this.container);
            const padBefore = parseFloat(this.horizontal ? cs.paddingLeft : cs.paddingTop) || 0;
            const padAfter = parseFloat(this.horizontal ? cs.paddingRight : cs.paddingBottom) || 0;
            const inner = this._viewportMain() - padBefore - padAfter;
            const rows = this.totalSize + this._insetStart + this._insetEnd;
            const pad = inner > 0 ? Math.max(0, inner - rows) : 0;
            if (Math.abs(pad - this._endPad) < 0.5) return;
            this._endPad = pad;
            this._placeSpacer();
        }

        /** Where row 0 starts, in the frame of `_scrollMain()`: past the
         *  end pad, the start inset and the slack. */
        _lead() {
            return this._endPad + this._insetStart + this._slack;
        }

        /** The spacer's leading margin: the end pad, the start inset and
         *  the slack (negative when rows above grew mid-fling). */
        _placeSpacer() {
            const lead = this._lead() + 'px';
            if (this.horizontal) {
                this.spacer.style.marginLeft = lead;
            } else {
                this.spacer.style.marginTop = lead;
            }
        }

        /** The spacer's extent: the rows and the end inset after them. */
        _sizeSpacer() {
            const extent = (this.totalSize + this._insetEnd) + 'px';
            if (this.horizontal) {
                this.spacer.style.width = extent;
            } else {
                this.spacer.style.height = extent;
            }
        }

        /** Trailing edge of grid-row `row`, in the same frame as
         *  `_scrollMain()` (container padding left out; it cancels). */
        _rowEnd(row) {
            return (this.prefixRow[row + 1] || 0) - this.mainSpacing + this._lead();
        }

        /** `EndAnchor::capture`: pinned, or the rows in view (last
         *  first) with the distance from each one's trailing edge to the
         *  viewport's. */
        _captureEndAnchor() {
            const scroll = this._scrollMain();
            const viewport = this._viewportMain();
            if (this._isAtEnd()) return { pinned: true, rows: [], scroll, viewport };
            const bottom = scroll + viewport;
            const L = this.lanes;
            const rows = [];
            for (const [idx, entry] of this.mountedByIdx) {
                const row = (idx / L) | 0;
                if (row >= this.rowCount) continue;
                const start = (this.prefixRow[row] || 0) + this._lead();
                const end = this._rowEnd(row);
                if (end <= scroll || start >= bottom) continue;
                rows.push({ key: entry.key, end, gap: bottom - end });
            }
            rows.sort((a, b) => b.end - a.end);
            return { pinned: false, rows, scroll, viewport };
        }

        /** Before a geometry change: if the reader has scrolled since the
         *  anchor was captured and the scroll event has not arrived yet
         *  (events come once a frame), recapture now, while `prefixRow`
         *  still holds the old geometry. Restoring a stale anchor would
         *  pull the reader back by what they just scrolled. Not when the
         *  viewport changed: then the scroll offset may be the browser's
         *  clamp, and the stored anchor is the reader's place. */
        _freshenEndAnchor() {
            const a = this._endAnchor;
            if (!a || a.scroll === undefined) return;
            if (Math.abs(this._viewportMain() - a.viewport) >= 0.5) return;
            if (Math.abs(this._scrollMain() - a.scroll) >= 0.5) {
                this._endAnchor = this._captureEndAnchor();
            }
        }

        /** `EndAnchor::restore`, applied to the scroller. Needs the new
         *  `prefixRow`, `keyToIdx`, spacer extent and pad. */
        _restoreEndAnchor(anchor) {
            if (!anchor) return;
            const viewport = this._viewportMain();
            const max = Math.max(0, this._contentMain() - viewport);
            if (anchor.pinned) {
                if (Math.abs(max - this._scrollMain()) >= 0.5) this._setScrollMain(max);
                return;
            }
            for (const a of anchor.rows) {
                const idx = this.keyToIdx.get(a.key);
                if (idx === undefined) continue;
                const row = (idx / this.lanes) | 0;
                this._correctTo(this._rowEnd(row) + a.gap - viewport);
                return;
            }
        }

        /** Report `onStartReached` (edge-triggered, re-armed on leaving:
         *  `EndReach::update_start`) and `onAtEnd` transitions
         *  (`AtEndWatch`). Author code: runs last, with the list's state
         *  settled. */
        _sampleEdges() {
            if (!this._onStartReached && !this._onAtEnd) return;
            const offset = this._scrollMain() - this._slack;
            const viewport = this._viewportMain();
            const content = this._contentMain();
            let start = false;
            if (this._onStartReached) {
                if (content <= viewport) {
                    this._startArmed = true;
                } else {
                    const inside = Math.max(0, offset) <= this._startThreshold;
                    if (inside && this._startArmed) {
                        this._startArmed = false;
                        start = true;
                    } else if (!inside) {
                        this._startArmed = true;
                    }
                }
            }
            let atEnd = null;
            if (this._onAtEnd) {
                const now = this._isAtEnd();
                if (now !== this._lastAtEnd) {
                    this._lastAtEnd = now;
                    atEnd = now;
                }
            }
            if (start) this._onStartReached();
            if (atEnd !== null && !this._released) this._onAtEnd(atEnd);
        }

        /**
         * Called by Rust from `configure_virtualizer_anchor`, once, before
         * the constructor's first `refresh()` runs (that is a microtask
         * away). `end` turns on end anchoring; the observers work in
         * either mode.
         */
        /** Live overscan, lanes and spacing. The axis is fixed at mount. */
        setLayout(overscan, lanesFixed, lanesMinCross, mainSpacing, crossSpacing) {
            this.cb.overscan = +overscan;
            this.lanesFixed = lanesFixed != null ? Math.max(1, lanesFixed | 0) : null;
            this.lanesMinCross = lanesMinCross != null ? +lanesMinCross : null;
            this.mainSpacing = +mainSpacing || 0;
            this.crossSpacing = +crossSpacing || 0;
            this.dataChanged();
        }

        /** Live `start_reached_threshold`; the next scroll sample uses it. */
        setStartThreshold(px) {
            this._startThreshold = Math.max(0, +px || 0);
        }

        configureAnchor(end, startThreshold, onStartReached, onAtEnd) {
            this.endMode = !!end;
            this._startThreshold = Math.max(0, +startThreshold || 0);
            this._onStartReached = onStartReached || null;
            this._onAtEnd = onAtEnd || null;
            if (this.endMode) {
                // Rule 1: start pinned, so the first fill opens at the end.
                this._endAnchor = { pinned: true, rows: [] };
                // Absolute rows already turn the browser's own scroll
                // anchoring off; say so, so a margin change can't engage it.
                this.container.style.overflowAnchor = 'none';
            }
        }

        /**
         * Called by Rust from `set_virtualizer_content_inset`, before the
         * first fill and on each change. A change keeps the reader's
         * place as any geometry change does: an end-anchored list
         * captures before and restores after (pinned stays pinned), a
         * start-anchored one keeps its first row in view where it was (at
         * the top of its range, it stays there).
         * Applied in a microtask, as `dataChanged` is: the window it
         * re-runs mounts rows, and the caller holds the backend borrow
         * `mountItem` needs.
         */
        setContentInset(start, end) {
            if (this._released) return;
            queueMicrotask(() => {
                if (this._released) return;
                start = Math.max(0, +start || 0);
                end = Math.max(0, +end || 0);
                if (start === this._insetStart && end === this._insetEnd) return;
                // A start-anchored list at the top of its range stays there,
                // showing the new start inset; otherwise its first row in
                // view holds.
                const anchor = this.endMode || this._scrollMain() <= 0.5 ? null : this._captureAnchor();
                if (this.endMode) this._freshenEndAnchor();
                this._insetStart = start;
                this._insetEnd = end;
                this._sizeSpacer();
                if (this.endMode) this._applyEndPad();
                this._placeSpacer();
                for (const [idx, entry] of this.mountedByIdx) this._positionEntry(idx, entry);
                if (this._restoreHeld()) {
                    // Held: the row the author jumped to stays put.
                } else if (this.endMode) {
                    this._restoreEndAnchor(this._endAnchor);
                } else {
                    this._restoreAnchor(anchor);
                }
                this.lastStart = -1;
                this.lastEnd = -1;
                this.update();
                if (this.endMode) this._endAnchor = this._captureEndAnchor();
                this._releaseHoldAtEnd();
                this._sampleEdges();
            });
        }

        /** `VirtualizerHandle::scroll_to_end`: scroll to the end; an
         *  end-anchored list is pinned again from here. */
        scrollToEnd() {
            if (this._released) return;
            this._settle();
            this._hold = null;
            this._setScrollMain(Math.max(0, this._contentMain() - this._viewportMain()));
            if (this.endMode) this._endAnchor = { pinned: true, rows: [] };
            queueMicrotask(() => {
                if (this._released) return;
                this.update();
            });
        }

        /** `VirtualizerHandle::is_at_end`. */
        isAtEnd() {
            return this._isAtEnd();
        }

        /**
         * Recompute visible range and apply mount/unmount diff.
         */
        update() {
            if (this._released) return;
            const L = this.lanes;
            // In the rows' own frame: `prefixRow` starts at row 0, which
            // sits `_lead()` into the scroll range.
            const scroll = this._scrollMain() - this._lead();
            const viewport = this.horizontal ? this.container.clientWidth : this.container.clientHeight;
            const buffer = viewport * (this.cb.overscan || 1.0);

            const startOffset = scroll - buffer;
            const endOffset = scroll + viewport + buffer;

            // Binary-search prefix-row sums for the first/last grid-row
            // overlapping the buffered window, then expand to item
            // indices. A grid-row of L lanes covers L consecutive
            // item indices.
            const n = this.cb.itemCount();
            const rowStart = this._findRowAtOffset(Math.max(0, startOffset));
            const rowEnd = Math.min(
                this.rowCount - 1,
                this._findRowAtOffset(Math.max(0, endOffset))
            );
            const start = rowStart * L;
            const end = Math.min(n - 1, (rowEnd + 1) * L - 1);

            if (start === this.lastStart && end === this.lastEnd) {
                // Range steady, but lane geometry may have shifted on a
                // resize — reposition mounted entries cheaply.
                for (const [idx, entry] of this.mountedByIdx) {
                    this._positionEntry(idx, entry);
                }
                return;
            }
            this.lastStart = start;
            this.lastEnd = end;

            // Unmount items outside [start, end].
            for (const [idx, _] of this.mountedByIdx) {
                if (idx < start || idx > end) {
                    this._unmountEntry(idx);
                }
            }

            // Mount items inside [start, end] not already mounted.
            for (let idx = start; idx <= end; idx++) {
                if (this.mountedByIdx.has(idx)) continue;
                this._mountIndex(idx);
            }

            // Reposition all currently-mounted entries (cheap; they
            // already exist, we just set top/left + cross size).
            for (const [idx, entry] of this.mountedByIdx) {
                this._positionEntry(idx, entry);
            }
        }

        /** Put `entry.node` among the spacer's children in ROW order:
         *  before the mounted entry with the next higher index, else
         *  last. Rows are absolutely-positioned siblings, so DOM order
         *  is their stacking order at equal `z-index` (and the hit
         *  order where they overlap); appending in mount order stacked
         *  a row scrolled in above over the row below it. Every
         *  backend breaks equal-z ties between rows by row index. */
        _placeInRowOrder(entry) {
            let next = null;
            for (const [idx, other] of this.mountedByIdx) {
                if (idx > entry.idx && (next === null || idx < next.idx)) next = other;
            }
            if (next) {
                if (entry.node.nextSibling !== next.node) this.spacer.insertBefore(entry.node, next.node);
            } else if (this.spacer.lastChild !== entry.node) {
                this.spacer.appendChild(entry.node);
            }
        }

        _mountIndex(idx) {
            const [node, scopeId] = this.cb.mountItem(idx);
            const key = this.cb.itemKey(idx);
            const size = this.cb.itemSize(idx);
            node.style.position = 'absolute';
            const entry = { node, scopeId, idx, key, size };
            this.mountedByIdx.set(idx, entry);
            this._placeInRowOrder(entry);
            this.keyToIdx.set(key, idx);
            this._positionEntry(idx, entry);

            // A measured row is measured once its content is in (see
            // `_queueMeasure`), and again by a ResizeObserver whenever
            // it changes size. We observe the main-axis dimension only:
            // the cross axis is pinned to the lane width.
            if (this.cb.measureSizes) {
                this._queueMeasure(entry);
                if (typeof ResizeObserver !== 'undefined') {
                    const obs = new ResizeObserver(() => {
                        if (this._released) return;
                        if (this._takeMeasure(entry)) this.refresh();
                    });
                    obs.observe(node);
                    entry.observer = obs;
                }
            }
        }

        /** Read `entry`'s rendered main-axis size; if it moved, store it
         *  here and in Rust. Returns whether it moved. A row with no
         *  layout box (the list detached, or under `display: none`)
         *  reads as 0 wide and 0 tall, which is not its size: skip it
         *  rather than store 0 for every row of a hidden list. */
        _takeMeasure(entry) {
            if (entry.node.getClientRects().length === 0) return false;
            const rect = entry.node.getBoundingClientRect();
            const size = this.horizontal ? rect.width : rect.height;
            if (Math.abs(size - entry.size) < 0.5) return false;
            entry.size = size;
            this.cb.setMeasuredSize(entry.scopeId, size);
            return true;
        }

        /**
         * Measure a newly mounted row in a microtask. Not synchronously:
         * `mountItem` leaves the row's classes and text in the backend's
         * microtask-flushed queues, so the row is not its real size until
         * those run, and this microtask is queued after them. Not by the
         * ResizeObserver alone: a row mounted from inside an observer
         * callback (a refresh that let more rows into the window) is
         * observed only in the NEXT frame, so it would paint once at its
         * estimate. Microtasks all run before the frame paints.
         */
        _queueMeasure(entry) {
            this._unmeasured.push(entry);
            if (this._measureQueued) return;
            this._measureQueued = true;
            queueMicrotask(() => {
                this._measureQueued = false;
                if (this._released) return;
                const batch = this._unmeasured;
                this._unmeasured = [];
                let moved = false;
                for (const e of batch) {
                    // Unmounted (or replaced) since it was queued.
                    if (this.mountedByIdx.get(e.idx) !== e) continue;
                    if (this._takeMeasure(e)) moved = true;
                }
                if (moved) this.refresh();
            });
        }

        _unmountEntry(idx) {
            const entry = this.mountedByIdx.get(idx);
            if (!entry) return;
            if (entry.observer) entry.observer.disconnect();
            if (entry.node.parentNode === this.spacer) {
                this.spacer.removeChild(entry.node);
            }
            this.cb.releaseItem(entry.scopeId);
            this.mountedByIdx.delete(idx);
        }

        /**
         * Place an entry at its (main, cross) position. Main offset
         * comes from its grid-row's prefix sum; cross offset + size
         * from its lane. In single-lane (list) mode the item fills the
         * cross axis.
         *
         * A known-size row fills its slot on the main axis by pinning BOTH
         * main edges, against the spacer: that stretches only a row whose
         * main extent is `auto`, so a row that sets its own height keeps it,
         * which is how a native row's layout root treats its slot. Not an
         * inline `height`: inline beats the row's class, so it would override
         * the author's. A measured row pins one edge: its content decides.
         */
        _positionEntry(idx, entry) {
            const L = this.lanes;
            const row = (idx / L) | 0;
            const lane = idx - row * L;
            const main = this.prefixRow[row] || 0;
            const crossOff = lane * (this.laneCross + this.crossSpacing);
            const node = entry.node;
            if (!this.cb.measureSizes) {
                const after = (this.totalSize + this._insetEnd - main - entry.size) + 'px';
                if (this.horizontal) {
                    node.style.right = after;
                } else {
                    node.style.bottom = after;
                }
            }
            if (this.horizontal) {
                node.style.left = main + 'px';
                if (L > 1) {
                    node.style.top = crossOff + 'px';
                    node.style.height = this.laneCross + 'px';
                } else {
                    node.style.top = '0';
                    node.style.height = '100%';
                }
            } else {
                node.style.top = main + 'px';
                if (L > 1) {
                    node.style.left = crossOff + 'px';
                    node.style.width = this.laneCross + 'px';
                } else {
                    node.style.left = '0';
                    node.style.width = '100%';
                }
            }
        }

        /**
         * Find the first grid-row `r` such that prefixRow[r+1] > offset.
         * Binary search. Clamps to [0, rowCount-1].
         */
        _findRowAtOffset(offset) {
            let lo = 0;
            let hi = this.prefixRow.length - 1;
            while (lo < hi) {
                const mid = (lo + hi) >> 1;
                if (this.prefixRow[mid + 1] > offset) {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            return lo;
        }

        /**
         * Scroll so item `idx` sits at the leading edge of the
         * scrollport. Called by Rust from
         * `VirtualizerHandle::scroll_to_index`.
         *
         * The target offset is the item's GRID-ROW origin, not the
         * item's own — in an L-lane grid, items `[r*L, (r+1)*L)` share
         * one main-axis offset, so scrolling "to item 5" of a 3-lane
         * grid means scrolling to row 1. `prefixRow` is only valid
         * after a `refresh()`, so a call landing before the
         * constructor's queued microtask clamps to 0 rather than
         * reading `undefined`.
         *
         * The window is re-run in a microtask rather than left to the
         * `scroll` event, so the rows at the target mount, are measured
         * (`_queueMeasure`) and anchored before the frame paints: the
         * first frame after the jump shows them at their real sizes,
         * not their estimates. A microtask, not now: the caller may
         * still hold the backend borrow `mountItem` needs.
         */
        scrollToIndex(idx) {
            if (this._released) return;
            const L = this.lanes || 1;
            const row = Math.max(0, (idx / L) | 0);
            const main = this.prefixRow[Math.min(row, this.rowCount)] || 0;
            this._settle();
            this._setScrollMain(main);
            // Hold the row while the rows the jump brings in measure: they
            // move it, and an end-anchored list would otherwise keep its LAST
            // row in view still (`AnchorDriver::hold_row`).
            if (idx < this.cb.itemCount()) {
                const at = this._scrollMain();
                this._hold = { key: this.cb.itemKey(idx), offset: main + this._lead() - at, at, content: null };
            }
            queueMicrotask(() => {
                if (this._released) return;
                this.update();
            });
        }

        /** Called by Rust when data changes (item_count effect fires).
         * Deferred to a microtask so we don't re-enter the
         * `WebBackend` RefCell while the framework still holds
         * `borrow_mut` from the call site that fired the data-change
         * effect. */
        dataChanged() {
            if (this._released) return;
            queueMicrotask(() => {
                if (this._released) return;
                this.refresh();
            });
        }

        /** Called by Rust from `release_virtualizer` when the
         * surrounding scope (a `when` branch, a `switch` arm, the
         * containing `Owner`) drops. Detaches every DOM listener,
         * disconnects all observers, unmounts everything currently
         * mounted, and flips `_released` so any late-firing handlers
         * (queued scroll/resize events, layout-change callbacks)
         * short-circuit instead of calling back into Rust closures
         * that may already have had their captured Signal scope
         * dropped.
         *
         * After `release()` the instance is inert; callers should
         * drop their references so JS can GC the instance + its
         * attached `_rust_cb_*` Closure wrappers. */
        release() {
            // Idempotent: a separate `_releasedFully` flag tracks
            // whether the full teardown has run. The Rust side may
            // set `_released = true` synchronously before invoking
            // `release()` from a microtask (see `release` in the
            // Rust virtualizer module). The `_released` flag is the
            // event-guard for queued listeners; this flag prevents
            // double-running the unmount loop.
            if (this._releasedFully) return;
            this._releasedFully = true;
            this._released = true;
            // 1. Stop listening for new scroll/resize events.
            this.container.removeEventListener('scroll', this._scrollHandler);
            this.container.removeEventListener('touchstart', this._touchStart);
            this.container.removeEventListener('touchend', this._touchEnd);
            this.container.removeEventListener('touchcancel', this._touchEnd);
            this.container.removeEventListener('wheel', this._wheel);
            this.container.removeEventListener('scrollend', this._scrollEnd);
            if (this._idleTimer !== null) {
                clearTimeout(this._idleTimer);
                this._idleTimer = null;
            }
            if (this._containerObserver) {
                this._containerObserver.disconnect();
                this._containerObserver = null;
            }
            // 2. Unmount everything currently in the window. This
            //    detaches each item's ResizeObserver too.
            //    `_unmountEntry` calls `releaseItem(scopeId)` back
            //    into Rust to drop the per-item Scope. By this
            //    point the framework's outer `borrow_mut()` has
            //    been released (the Rust caller microtask-defers
            //    this release call), so per-item Scope drops are
            //    free to re-borrow the backend via
            //    `on_node_unstyled` / similar paths.
            for (const idx of Array.from(this.mountedByIdx.keys())) {
                this._unmountEntry(idx);
            }
            // 3. Clear the spacer so the DOM tree is empty too.
            if (this.spacer && this.spacer.parentNode === this.container) {
                this.container.removeChild(this.spacer);
            }
        }
    }

    window.__idealystVirtualizer = Virtualizer;
})();
