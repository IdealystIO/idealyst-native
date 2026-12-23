package io.idealyst.runtime

import android.content.Context
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.graphics.Rect
import androidx.recyclerview.widget.DiffUtil
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.OrientationHelper
import androidx.recyclerview.widget.RecyclerView
import androidx.recyclerview.widget.SimpleItemAnimator
import kotlin.math.roundToInt

/**
 * RecyclerView adapter whose data lives on the Rust side. Every
 * lifecycle event trampolines through a small set of `native*` calls
 * which the framework backend implements as JNI exports.
 *
 * Item identity: keys come from Rust as `Long` (the framework's `u64`
 * item key, narrowed). `setHasStableIds(true)` is required so
 * RecyclerView can match positions to keys across data changes.
 *
 * Recycling: every holder owns a stable [RustRowContainer]. On bind,
 * the previous child (if any) is released back to Rust and removed;
 * the new child returned by `nativeMountItem` is added. RecyclerView
 * doesn't see Rust scope ids — it only sees the holder's container
 * view, which therefore also carries the row's stacking Z (see
 * [RustRowContainer]).
 */
class RustListAdapter(private val nativePtr: Long) :
    RecyclerView.Adapter<RustListAdapter.RustViewHolder>() {

    init {
        setHasStableIds(true)
    }

    private var list: RecyclerView? = null

    /** Snapshot of item keys at the last `notifyDataSetChanged` /
     *  diff-driven update. Used as the "old list" input to DiffUtil
     *  on the next `dataChanged` call. */
    private var lastKeys: LongArray = LongArray(0)

    override fun getItemCount(): Int = nativeItemCount(nativePtr)

    /**
     * A changed survivor (same key, different item — FRAMEWORK-NOTES
     * #50) is rebound through `notifyItemChanged`. The default item
     * animator runs that as a crossfade between TWO holders, briefly
     * showing the old row over the new one and releasing/mounting on a
     * different holder than the one on screen. Rows here are rebuilt
     * wholesale from Rust, so the swap must be an in-place rebind —
     * matching web, where the stale row is replaced without animation.
     * Insert/remove/move animations are unaffected.
     */
    override fun onAttachedToRecyclerView(recyclerView: RecyclerView) {
        super.onAttachedToRecyclerView(recyclerView)
        list = recyclerView
        (recyclerView.itemAnimator as? SimpleItemAnimator)?.supportsChangeAnimations = false
    }

    override fun getItemViewType(position: Int): Int = 0

    override fun getItemId(position: Int): Long = nativeItemKey(nativePtr, position)

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): RustViewHolder {
        val container = RustRowContainer(parent.context)
        // The main axis is set per item at bind.
        container.layoutParams = RecyclerView.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
        )
        return RustViewHolder(container)
    }

    override fun onBindViewHolder(holder: RustViewHolder, position: Int) {
        releasePreviousChild(holder)
        val horizontal =
            (list?.layoutManager as? LinearLayoutManager)?.orientation == RecyclerView.HORIZONTAL
        // The row's slot: the author's size on the main axis (a measured
        // list wraps its row instead, which the layout pass sizes to its
        // content), the lane on the cross axis.
        val main = nativeKnownItemSize(nativePtr, position)
        val mainPx = if (main < 0f) {
            ViewGroup.LayoutParams.WRAP_CONTENT
        } else {
            (main * holder.container.resources.displayMetrics.density).roundToInt()
        }
        holder.container.layoutParams.apply {
            width = if (horizontal) mainPx else ViewGroup.LayoutParams.MATCH_PARENT
            height = if (horizontal) ViewGroup.LayoutParams.MATCH_PARENT else mainPx
        }
        val mount = nativeMountItem(nativePtr, position, horizontal)
        holder.scopeId = mount.scopeId
        holder.container.itemKey = getItemId(position)
        holder.container.listPtr = nativePtr
        holder.container.scopeId = mount.scopeId
        holder.container.addView(mount.view)
        // The item root's Z was written while it was realized, before
        // it had this parent; copy it up so the row orders against its
        // neighbours from the first frame. Unconditional, so a holder
        // last bound to a raised item drops back to 0 for a flat one.
        holder.container.translationZ = mount.view.translationZ
        // Hook a layout listener that pushes the rendered size back to
        // Rust on every layout pass. The framework's measured-size
        // cache only updates if the size actually changed, so the
        // listener firing on every layout is safe.
        val listener = View.OnLayoutChangeListener { v, _, top, _, bottom, _, oldTop, _, oldBottom ->
            // We always pin to the main-axis size of the holder's
            // container. The adapter doesn't know the layout
            // orientation here, so push the *height* unconditionally;
            // horizontal lists tell the framework "this is the width"
            // via the orientation set on construction — framework
            // side picks the axis it cares about.
            val density = v.resources.displayMetrics.density
            val size = (bottom - top).toFloat()
            val oldSize = (oldBottom - oldTop).toFloat()
            if (kotlin.math.abs(size - oldSize) > 0.5f) {
                nativeSetMeasuredSize(nativePtr, holder.scopeId, size / density)
            }
        }
        holder.layoutListener = listener
        holder.container.addOnLayoutChangeListener(listener)
    }

    override fun onViewRecycled(holder: RustViewHolder) {
        releasePreviousChild(holder)
    }

    private fun releasePreviousChild(holder: RustViewHolder) {
        if (holder.scopeId != 0L) {
            nativeReleaseItem(nativePtr, holder.scopeId)
            holder.scopeId = 0L
        }
        holder.container.scopeId = 0L
        holder.layoutListener?.let { holder.container.removeOnLayoutChangeListener(it) }
        holder.layoutListener = null
        holder.container.removeAllViews()
        // An empty holder (parked in the recycled pool) carries no row,
        // so it must not keep the released item's raise.
        holder.container.translationZ = 0f
    }

    /**
     * Called from Rust when the underlying data changes. Computes a
     * key diff against the previous snapshot and dispatches granular
     * RecyclerView updates so insertions/removals animate and
     * surviving items don't rebind.
     */
    fun dataChanged() {
        val newCount = nativeItemCount(nativePtr)
        val newKeys = LongArray(newCount) { nativeItemKey(nativePtr, it) }

        val oldKeys = lastKeys
        lastKeys = newKeys

        val diff = DiffUtil.calculateDiff(object : DiffUtil.Callback() {
            override fun getOldListSize(): Int = oldKeys.size
            override fun getNewListSize(): Int = newKeys.size
            override fun areItemsTheSame(oldItemPosition: Int, newItemPosition: Int): Boolean =
                oldKeys[oldItemPosition] == newKeys[newItemPosition]

            // Same key: ask Rust whether the item the live row was
            // rendered from still equals the item now at this position
            // (`VirtualizerCallbacks::item_changed`, FRAMEWORK-NOTES
            // #50). Unchanged → no rebind, so the row's native views
            // (focus, scroll, row-local state) survive unrelated edits;
            // changed → DiffUtil dispatches `notifyItemChanged` and the
            // holder rebinds with fresh content. Web's virtualizer.js
            // makes the identical decision in `refresh()`.
            override fun areContentsTheSame(oldItemPosition: Int, newItemPosition: Int): Boolean =
                !nativeItemChanged(nativePtr, newItemPosition)
        })
        diff.dispatchUpdatesTo(this)
    }

    class RustViewHolder(val container: RustRowContainer) : RecyclerView.ViewHolder(container) {
        var scopeId: Long = 0
        var layoutListener: View.OnLayoutChangeListener? = null
    }

    private external fun nativeItemCount(ptr: Long): Int
    private external fun nativeItemKey(ptr: Long, position: Int): Long
    private external fun nativeItemChanged(ptr: Long, position: Int): Boolean
    private external fun nativeKnownItemSize(ptr: Long, position: Int): Float
    private external fun nativeMountItem(ptr: Long, position: Int, horizontal: Boolean): MountResult
    private external fun nativeReleaseItem(ptr: Long, scopeId: Long)
    private external fun nativeSetMeasuredSize(ptr: Long, scopeId: Long, size: Float)

    /** Cleanup hook so the framework can drop the leaked callbacks box.
     *  Called from the adapter's `onDetachedFromRecyclerView` or from
     *  application teardown. */
    external fun nativeDrop(ptr: Long)

    /** Result of `nativeMountItem`. Bundles the freshly-built native
     *  View with the scope id Rust allocated for it. */
    class MountResult(val view: View, val scopeId: Long)
}

/**
 * The ViewHolder item view a virtualizer row's item root is mounted
 * into — the view RecyclerView actually lays out, draws and dispatches
 * touches over as a sibling of the other rows.
 *
 * Stacking: `StyleRules::z_index` orders an item root against the
 * neighbouring ROWS (on web the item roots are plain siblings in one
 * container). ViewGroup orders drawing and touch dispatch by each
 * child's Z, and a child's Z only orders it among ITS parent's
 * children, so the item root's `translationZ` alone would order it
 * inside this one-child container and nowhere else. The container
 * therefore carries the same Z as its item root: copied at bind,
 * reset on release, and kept in sync by [setStackingZ], through which
 * the Rust backend writes every stacking Z (static style apply and
 * animated `ZIndex`). No background, so the raised container has no
 * outline and casts no elevation shadow.
 *
 * Overflow: `clipChildren = false` stops the container clipping its own
 * row, so rows whose SLOTS overlap (a negative gap) paint by Z. The
 * RecyclerView leaves its row containers unclipped too and cuts only at its
 * viewport, so a row moved past its slot by a transform draws there as on
 * web; touches in that overflow still go to the neighbour whose container
 * bounds hold the point.
 *
 * Size: [onMeasure] asks Rust for the row's Taffy frame, the size the next
 * layout pass gives the row, rather than measuring the row's views. Their
 * own size differs (a label's text height is not rounded to whole dp the
 * way the label's layout leaf is), and RecyclerView places rows by what it
 * measures: the pass would then resize rows already placed, which an
 * end-anchored list turns into a scroll.
 */
class RustRowContainer(context: Context) : FrameLayout(context) {
    init {
        clipChildren = false
    }

    /** The item key of the row this container hosts, for [RustEndAnchor]. */
    var itemKey: Long = 0L

    /** The list's callbacks pointer and the hosted row's scope id, which
     *  name the row to Rust; `scopeId` is 0 while no row is bound. */
    var listPtr: Long = 0L
    var scopeId: Long = 0L

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val row = if (scopeId != 0L && childCount == 1) getChildAt(0) else null
        val packed = if (row == null) -1L else nativeMeasureRow(
            listPtr,
            scopeId,
            exactSize(widthMeasureSpec),
            exactSize(heightMeasureSpec),
        )
        if (row == null || packed < 0L) {
            super.onMeasure(widthMeasureSpec, heightMeasureSpec)
            return
        }
        val width = (packed ushr 32).toInt()
        val height = (packed and 0xffffffffL).toInt()
        row.measure(
            MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(height, MeasureSpec.EXACTLY),
        )
        setMeasuredDimension(width, height)
    }

    private fun exactSize(spec: Int): Int =
        if (MeasureSpec.getMode(spec) == MeasureSpec.EXACTLY) MeasureSpec.getSize(spec) else -1

    private external fun nativeMeasureRow(listPtr: Long, scopeId: Long, widthPx: Int, heightPx: Int): Long

    companion object {
        /**
         * Write a stacking `translationZ` (device px) on [view]; when
         * [view] is a mounted row's item root, raise its row container
         * to match. Any other view's parent is never a
         * [RustRowContainer], and a released item root has no parent.
         */
        @JvmStatic
        fun setStackingZ(view: View, z: Float) {
            view.translationZ = z
            (view.parent as? RustRowContainer)?.translationZ = z
        }
    }
}

/**
 * Forwards `RecyclerView` scroll offsets to the framework's author
 * `on_scroll` callback.
 *
 * Offsets are reported in **device pixels converted to dp**, because
 * every other offset the framework exposes (web CSS px, UIKit points,
 * AppKit points) is density-independent — reporting raw Android pixels
 * here would make the same gesture produce a 3× larger number on a
 * phone than on the web, which is exactly the per-platform divergence
 * the backend seam exists to absorb.
 *
 * The offset is summed in Rust from the rows' sizes, starting at the first
 * laid-out row ([RustListPosition.first]): `computeVerticalScrollOffset`
 * is the average laid-out row's size times the first row's index, wrong
 * once rows differ in size.
 *
 * Attached only when the author supplied a handler; a virtualizer
 * without `on_scroll` installs no listener at all.
 */
class RustScrollListener(private val nativePtr: Long) : RecyclerView.OnScrollListener() {
    override fun onScrolled(recyclerView: RecyclerView, dx: Int, dy: Int) {
        val horizontal = recyclerView.layoutManager?.canScrollHorizontally() ?: false
        nativeOnScroll(nativePtr, recyclerView, horizontal)
    }

    private external fun nativeOnScroll(ptr: Long, list: RecyclerView, horizontal: Boolean)
}

/**
 * Where a list's first laid-out row is, for the exact offset Rust sums from
 * the rows' sizes (`list_offset_policy`).
 */
object RustListPosition {
    /**
     * `[index, leading, lanes]` of the first item laid out at or past the
     * viewport's leading edge: its adapter position, its *decorated* leading
     * edge relative to the viewport's (inside the padding) in dp, negative
     * once scrolled above it, and the live span count. Decorated, because
     * [RustGridSpacingDecoration] puts each row's gap above it, and the
     * offset Rust sums counts the gaps. `null` before the first layout.
     */
    @JvmStatic
    fun first(rv: RecyclerView): DoubleArray? {
        val lm = rv.layoutManager as? LinearLayoutManager ?: return null
        val density = rv.resources.displayMetrics.density
        if (density <= 0f) return null
        val position = lm.findFirstVisibleItemPosition()
        if (position == RecyclerView.NO_POSITION) return null
        val view = lm.findViewByPosition(position) ?: return null
        val helper = OrientationHelper.createOrientationHelper(lm, lm.orientation)
        val leading = helper.getDecoratedStart(view) - helper.startAfterPadding
        return doubleArrayOf(position.toDouble(), (leading / density).toDouble(), lanes(rv).toDouble())
    }

    /** The live span count: a grid's lanes, 1 for a list. */
    @JvmStatic
    fun lanes(rv: RecyclerView): Int = (rv.layoutManager as? GridLayoutManager)?.spanCount ?: 1
}

/**
 * Reports a `RecyclerView`'s position to the backend's `on_end_reached`
 * watcher, looked up by [scrollKey]. `onScrolled` also fires after a layout
 * with `dx == dy == 0`, which is how a list that grew hears about it.
 *
 * `compute*ScrollOffset` / `Range` are estimates from the average height of
 * the rows laid out right now, so with rows of different heights they need
 * not add up at the very bottom. With the last row fully on screen the
 * reader IS at the end, whatever the estimate says, and the offset is
 * reported as such.
 */
class RustEndReachListener(
    private val scrollKey: Long,
    private val horizontal: Boolean,
) : RecyclerView.OnScrollListener() {
    override fun onScrolled(recyclerView: RecyclerView, dx: Int, dy: Int) {
        val extent: Int
        val range: Int
        val offset: Int
        if (horizontal) {
            extent = recyclerView.computeHorizontalScrollExtent()
            range = recyclerView.computeHorizontalScrollRange()
            offset = recyclerView.computeHorizontalScrollOffset()
        } else {
            extent = recyclerView.computeVerticalScrollExtent()
            range = recyclerView.computeVerticalScrollRange()
            offset = recyclerView.computeVerticalScrollOffset()
        }
        val last = (recyclerView.adapter?.itemCount ?: 0) - 1
        val lastRowShown = last >= 0 &&
            (recyclerView.layoutManager as? LinearLayoutManager)
                ?.findLastCompletelyVisibleItemPosition() == last
        nativeOnScrolled(
            scrollKey,
            if (lastRowShown) maxOf(offset, range - extent) else offset,
            extent,
            range,
        )
    }

    private external fun nativeOnScrolled(key: Long, offset: Int, viewport: Int, content: Int)
}

/**
 * The layout managers a virtualizer uses: each runs [RustEndAnchor] around
 * its own `onLayoutChildren`. [anchorKey] is the list's view key, set from
 * Rust when the list is end-anchored or observes its edges; 0 otherwise,
 * and then the anchor does nothing.
 */
interface RustAnchoredLayoutManager {
    var anchorKey: Long
    val anchorDensity: Float
}

/**
 * End anchoring (`ListAnchor::End`) and the edge observers of a
 * `RecyclerView`. The rules and their frame live in Rust
 * (`list_anchor_policy`); this side takes the readings and applies the
 * result.
 *
 * Every layout pass: before the toolkit lays out, a pinned list whose last
 * row is not laid out asks for it with `scrollToPosition` (consumed by the
 * same pass). After it, a snapshot of the laid-out rows goes to Rust, which
 * answers with a shift (rows of short content move to the end, rule 4) and
 * a scroll that puts the reader back (rules 2 and 3). The scroll is
 * `scrollVerticallyBy` inside `onLayoutChildren`, the way
 * `LinearLayoutManager` closes its own end gap, so no frame shows the
 * uncorrected layout. Grids go the same way: `GridLayoutManager` has no
 * `stackFromEnd`.
 *
 * A scroll with a nonzero delta (the reader's, or `scrollBy`) recaptures
 * the reader's place ([RustEndAnchorListener]); the zero-delta report
 * `RecyclerView` sends after a layout does not, the pass already settled.
 *
 * Positions are dp along the scroll axis, relative to the viewport's
 * leading edge inside the list's padding.
 */
object RustEndAnchor {
    @JvmStatic
    fun beforeLayout(lm: LinearLayoutManager, key: Long) {
        if (key == 0L) return
        val last = lm.itemCount - 1
        if (last >= 0 && nativePinned(key) && lm.findViewByPosition(last) == null) {
            lm.scrollToPosition(last)
        }
    }

    @JvmStatic
    fun afterLayout(
        lm: LinearLayoutManager,
        key: Long,
        density: Float,
        recycler: RecyclerView.Recycler,
        state: RecyclerView.State,
    ) {
        if (key == 0L || state.isPreLayout || density <= 0f) return
        val vertical = lm.orientation == RecyclerView.VERTICAL
        val before = Snapshot.of(lm, density, estimatedOffset(lm, state, vertical) / density)
        val r = before.send { v, o, k, s, e, f, l -> nativeLayout(key, v, o, k, s, e, f, l) } ?: return
        val shift = (r[1] * density).roundToInt()
        if (shift != 0) {
            if (vertical) lm.offsetChildrenVertical(shift) else lm.offsetChildrenHorizontal(shift)
        }
        val delta = (r[0] * density).roundToInt()
        if (delta != 0) {
            if (vertical) lm.scrollVerticallyBy(delta, recycler, state)
            else lm.scrollHorizontallyBy(delta, recycler, state)
        }
        val after = Snapshot.of(lm, density, estimatedOffset(lm, state, vertical) / density)
        after.send { v, o, k, s, e, f, l -> nativeSettled(key, v, o, k, s, e, f, l) }
    }

    @JvmStatic
    fun scrolled(rv: RecyclerView, key: Long) {
        val lm = rv.layoutManager as? LinearLayoutManager ?: return
        val density = rv.resources.displayMetrics.density
        if (density <= 0f) return
        val offset = if (lm.orientation == RecyclerView.VERTICAL) {
            rv.computeVerticalScrollOffset()
        } else {
            rv.computeHorizontalScrollOffset()
        }
        Snapshot.of(lm, density, offset / density)
            .send { v, o, k, s, e, f, l -> nativeScrolled(key, v, o, k, s, e, f, l) }
    }

    private fun estimatedOffset(lm: LinearLayoutManager, state: RecyclerView.State, vertical: Boolean): Int =
        if (vertical) lm.computeVerticalScrollOffset(state) else lm.computeHorizontalScrollOffset(state)

    /** The laid-out rows, in dp from the viewport's leading edge. */
    private class Snapshot(
        val viewport: Float,
        val estimatedOffset: Float,
        val keys: LongArray,
        val starts: FloatArray,
        val ends: FloatArray,
        /** Row 0's leading edge, NaN when it is not laid out. */
        val first: Float,
        /** The last row's trailing edge, NaN when it is not laid out. */
        val last: Float,
    ) {
        fun <R> send(f: (Float, Float, LongArray, FloatArray, FloatArray, Float, Float) -> R): R =
            f(viewport, estimatedOffset, keys, starts, ends, first, last)

        companion object {
            fun of(lm: LinearLayoutManager, density: Float, estimatedOffset: Float): Snapshot {
                val helper = OrientationHelper.createOrientationHelper(lm, lm.orientation)
                val lead = helper.startAfterPadding
                val lastPos = lm.itemCount - 1
                val keys = ArrayList<Long>(lm.childCount)
                val starts = ArrayList<Float>(lm.childCount)
                val ends = ArrayList<Float>(lm.childCount)
                var first = Float.NaN
                var last = Float.NaN
                for (i in 0 until lm.childCount) {
                    val child = lm.getChildAt(i) ?: continue
                    val params = child.layoutParams as? RecyclerView.LayoutParams ?: continue
                    // A row animating out is not part of the new layout.
                    if (params.isItemRemoved) continue
                    val pos = lm.getPosition(child)
                    if (pos == RecyclerView.NO_POSITION) continue
                    val start = (helper.getDecoratedStart(child) - lead) / density
                    val end = (helper.getDecoratedEnd(child) - lead) / density
                    keys.add((child as? RustRowContainer)?.itemKey ?: continue)
                    starts.add(start)
                    ends.add(end)
                    if (pos == 0) first = start
                    if (pos == lastPos) last = end
                }
                return Snapshot(
                    helper.totalSpace / density,
                    estimatedOffset,
                    keys.toLongArray(),
                    starts.toFloatArray(),
                    ends.toFloatArray(),
                    first,
                    last,
                )
            }
        }
    }

    @JvmStatic private external fun nativePinned(key: Long): Boolean

    @JvmStatic private external fun nativeLayout(
        key: Long, viewport: Float, estimatedOffset: Float,
        keys: LongArray, starts: FloatArray, ends: FloatArray, first: Float, last: Float,
    ): FloatArray?

    @JvmStatic private external fun nativeSettled(
        key: Long, viewport: Float, estimatedOffset: Float,
        keys: LongArray, starts: FloatArray, ends: FloatArray, first: Float, last: Float,
    )

    @JvmStatic private external fun nativeScrolled(
        key: Long, viewport: Float, estimatedOffset: Float,
        keys: LongArray, starts: FloatArray, ends: FloatArray, first: Float, last: Float,
    )
}

/** A scroll with a nonzero delta reaches [RustEndAnchor]. */
class RustEndAnchorListener(private val key: Long) : RecyclerView.OnScrollListener() {
    override fun onScrolled(recyclerView: RecyclerView, dx: Int, dy: Int) {
        if (dx == 0 && dy == 0) return
        RustEndAnchor.scrolled(recyclerView, key)
    }
}

/**
 * `LinearLayoutManager` that pre-lays-out extra pixels off-screen so
 * scrolling has work to do before the next bind cycle. The framework
 * passes `overscan` as a fraction-of-viewport multiplier; we compute
 * the pixel extent against the parent's measured size and clamp to a
 * sensible floor.
 */
class RustLinearLayoutManager(
    context: Context,
    orientation: Int,
    var overscanFactor: Float,
) : LinearLayoutManager(context, orientation, false), RustAnchoredLayoutManager {
    override var anchorKey: Long = 0L
    override val anchorDensity: Float = context.resources.displayMetrics.density

    override fun onLayoutChildren(recycler: RecyclerView.Recycler, state: RecyclerView.State) {
        RustEndAnchor.beforeLayout(this, anchorKey)
        super.onLayoutChildren(recycler, state)
        RustEndAnchor.afterLayout(this, anchorKey, anchorDensity, recycler, state)
    }

    override fun calculateExtraLayoutSpace(state: RecyclerView.State, extraLayoutSpace: IntArray) {
        val extent = if (orientation == HORIZONTAL) width else height
        val px = (extent * overscanFactor).toInt().coerceAtLeast(0)
        extraLayoutSpace[0] = px
        extraLayoutSpace[1] = px
    }
}

/**
 * Fixed-span grid layout manager. `spanCount` lanes along the cross
 * axis; mirrors the framework's `Lanes::Fixed(N)`. Honors the same
 * overscan factor as the linear manager.
 */
class RustGridLayoutManager(
    context: Context,
    spanCount: Int,
    orientation: Int,
    var overscanFactor: Float,
) : GridLayoutManager(context, spanCount, orientation, false), RustAnchoredLayoutManager {
    override var anchorKey: Long = 0L
    override val anchorDensity: Float = context.resources.displayMetrics.density

    override fun onLayoutChildren(recycler: RecyclerView.Recycler, state: RecyclerView.State) {
        RustEndAnchor.beforeLayout(this, anchorKey)
        super.onLayoutChildren(recycler, state)
        RustEndAnchor.afterLayout(this, anchorKey, anchorDensity, recycler, state)
    }

    override fun calculateExtraLayoutSpace(state: RecyclerView.State, extraLayoutSpace: IntArray) {
        val extent = if (orientation == HORIZONTAL) width else height
        val px = (extent * overscanFactor).toInt().coerceAtLeast(0)
        extraLayoutSpace[0] = px
        extraLayoutSpace[1] = px
    }
}

/**
 * Responsive grid layout manager: derives its span count from the
 * available cross-axis extent — the largest N whose lanes are each at
 * least `minCrossDp` (density-independent) wide, accounting for the
 * inter-lane gap. Mirrors the framework's `Lanes::AutoFit` and CSS
 * `repeat(auto-fill, minmax(min, 1fr))`. Recomputes on every layout
 * pass so a rotation / resize re-lanes the grid.
 */
class RustAutofitGridLayoutManager(
    context: Context,
    minCrossDp: Float,
    crossSpacingDp: Float,
    orientation: Int,
    var overscanFactor: Float,
) : GridLayoutManager(context, 1, orientation, false), RustAnchoredLayoutManager {
    override var anchorKey: Long = 0L
    private val density = context.resources.displayMetrics.density
    override val anchorDensity: Float = density
    private val minCrossPx = (minCrossDp * density).toInt().coerceAtLeast(1)
    private val crossSpacingPx = (crossSpacingDp * density).toInt().coerceAtLeast(0)
    private var lastCross = -1

    override fun onLayoutChildren(
        recycler: RecyclerView.Recycler,
        state: RecyclerView.State,
    ) {
        val cross = if (orientation == HORIZONTAL) height else width
        if (cross > 0 && cross != lastCross) {
            lastCross = cross
            // N*min + (N-1)*gap <= cross  =>  N <= (cross+gap)/(min+gap)
            val n = ((cross + crossSpacingPx) / (minCrossPx + crossSpacingPx)).coerceAtLeast(1)
            if (n != spanCount) spanCount = n
        }
        RustEndAnchor.beforeLayout(this, anchorKey)
        super.onLayoutChildren(recycler, state)
        RustEndAnchor.afterLayout(this, anchorKey, anchorDensity, recycler, state)
    }

    override fun calculateExtraLayoutSpace(state: RecyclerView.State, extraLayoutSpace: IntArray) {
        val extent = if (orientation == HORIZONTAL) width else height
        val px = (extent * overscanFactor).toInt().coerceAtLeast(0)
        extraLayoutSpace[0] = px
        extraLayoutSpace[1] = px
    }
}

/**
 * Distributes inter-row (`mainDp`) and inter-lane (`crossDp`) gaps for
 * a grid. Reads the live span count off the `GridLayoutManager` so it
 * works for both fixed and autofit grids. The cross gap is split so
 * every lane keeps an equal width regardless of position. Values are
 * supplied in density-independent units and scaled here.
 */
class RustGridSpacingDecoration(
    mainDp: Float,
    crossDp: Float,
    private val orientation: Int,
) : RecyclerView.ItemDecoration() {
    private var density = 1f
    private var mainDpRaw = mainDp
    private var crossDpRaw = crossDp

    /** A live `gap` / `spacing`; the caller invalidates the decorations. */
    fun set(mainDp: Float, crossDp: Float) {
        mainDpRaw = mainDp
        crossDpRaw = crossDp
    }

    override fun getItemOffsets(
        outRect: Rect,
        view: View,
        parent: RecyclerView,
        state: RecyclerView.State,
    ) {
        density = parent.context.resources.displayMetrics.density
        val mainPx = (mainDpRaw * density).toInt()
        val crossPx = (crossDpRaw * density).toInt()
        val lm = parent.layoutManager
        val spanCount = if (lm is GridLayoutManager) lm.spanCount else 1
        val pos = parent.getChildAdapterPosition(view)
        if (pos < 0) return
        val lane = pos % spanCount
        val notFirstRow = pos >= spanCount
        if (orientation == RecyclerView.VERTICAL) {
            // Equal-width column distribution of the cross gap.
            outRect.left = lane * crossPx / spanCount
            outRect.right = crossPx - (lane + 1) * crossPx / spanCount
            if (notFirstRow) outRect.top = mainPx
        } else {
            outRect.top = lane * crossPx / spanCount
            outRect.bottom = crossPx - (lane + 1) * crossPx / spanCount
            if (notFirstRow) outRect.left = mainPx
        }
    }
}

/**
 * A list's content inset (`ContentInset`): empty scroll range before its
 * first row and after its last, as decoration on the first and last rows'
 * items. `RecyclerView` lays out and scrolls decorated boxes, and
 * [RustEndAnchor]'s snapshot and [RustListPosition] read them, so the
 * inset is part of the scroll range and of the anchor geometry. Values are
 * in dp and scaled here.
 *
 * `RecyclerView` caches each item's decoration offsets and does not ask
 * again when items are added or removed, so the row that stops being the
 * last would keep the end inset. An adapter observer invalidates the
 * offsets on every data change.
 */
class RustContentInsetDecoration private constructor() : RecyclerView.ItemDecoration() {
    private var startDp = 0f
    private var endDp = 0f

    override fun getItemOffsets(outRect: Rect, view: View, parent: RecyclerView, state: RecyclerView.State) {
        val pos = parent.getChildAdapterPosition(view)
        if (pos < 0) return
        val density = parent.context.resources.displayMetrics.density
        val lanes = (parent.layoutManager as? GridLayoutManager)?.spanCount ?: 1
        val count = state.itemCount
        val vertical = (parent.layoutManager as? LinearLayoutManager)?.orientation != RecyclerView.HORIZONTAL
        if (pos < lanes) {
            val px = (startDp * density).roundToInt()
            if (vertical) outRect.top += px else outRect.left += px
        }
        if (count > 0 && pos / lanes == (count - 1) / lanes) {
            val px = (endDp * density).roundToInt()
            if (vertical) outRect.bottom += px else outRect.right += px
        }
    }

    companion object {
        /** Called from Rust (`set_virtualizer_content_inset`). */
        @JvmStatic
        fun set(rv: RecyclerView, startDp: Float, endDp: Float) {
            var decoration: RustContentInsetDecoration? = null
            for (i in 0 until rv.itemDecorationCount) {
                decoration = rv.getItemDecorationAt(i) as? RustContentInsetDecoration ?: continue
                break
            }
            if (decoration == null) {
                val added = RustContentInsetDecoration()
                rv.addItemDecoration(added)
                rv.adapter?.registerAdapterDataObserver(object : RecyclerView.AdapterDataObserver() {
                    override fun onChanged() = invalidate(rv)
                    override fun onItemRangeInserted(positionStart: Int, itemCount: Int) = invalidate(rv)
                    override fun onItemRangeRemoved(positionStart: Int, itemCount: Int) = invalidate(rv)
                    override fun onItemRangeMoved(fromPosition: Int, toPosition: Int, itemCount: Int) = invalidate(rv)
                })
                decoration = added
            }
            if (decoration.startDp == startDp && decoration.endDp == endDp) return
            decoration.startDp = startDp
            decoration.endDp = endDp
            invalidate(rv)
        }

        /** `invalidateItemDecorations` refuses to run inside a layout or
         *  scroll; one reported from there goes on the next frame. */
        private fun invalidate(rv: RecyclerView) {
            if (rv.isComputingLayout) rv.post { rv.invalidateItemDecorations() } else rv.invalidateItemDecorations()
        }
    }
}
