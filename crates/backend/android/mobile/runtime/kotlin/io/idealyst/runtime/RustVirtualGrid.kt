package io.idealyst.runtime

import android.content.Context
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewConfiguration
import android.widget.OverScroller
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Two-axis scrolling container for the framework's `virtual_grid`.
 *
 * ## Why not RecyclerView
 *
 * The 1-D virtualizer uses `RecyclerView` because a stock
 * `LinearLayoutManager` / `GridLayoutManager` gives it recycling for
 * free. Neither scrolls two axes: `canScrollHorizontally` and
 * `canScrollVertically` are mutually exclusive in every stock manager,
 * so a grid would need a custom `LayoutManager` re-implementing
 * `onLayoutChildren`, both `scroll*By` methods, recycling and saved
 * state — several hundred lines re-deriving a visible-rect search that
 * `runtime_shared::primitives::virtual_grid::GridMetrics` already
 * performs for every other backend.
 *
 * So this is a plain `ViewGroup` that scrolls itself, and Rust decides
 * which cells exist and where. Android diverges in MECHANISM
 * (`scrollTo` + `OverScroller` fling vs a `<div>`'s native overflow);
 * the observable behavior converges (CLAUDE.md §7).
 *
 * ## Layout contract
 *
 * Children are positioned in CONTENT space by the Rust side, which
 * calls `setCellFrame` after adding each cell. `onLayout` then applies
 * those stored frames verbatim — this view never measures or arranges
 * children itself, because their geometry comes from the grid's column
 * and row metrics, not from Android's measure pass.
 *
 * Scroll position is applied with `scrollTo`, which offsets the whole
 * child canvas — so a cell's stored frame stays in content space and
 * never has to be rewritten as the user scrolls.
 */
class RustVirtualGrid(context: Context, private val nativePtr: Long) : ViewGroup(context), RustScroller {

    override val nestedScroll = RustNestedScroll(this)

    private val scroller = OverScroller(context)
    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop
    private val minFling = ViewConfiguration.get(context).scaledMinimumFlingVelocity
    private val maxFling = ViewConfiguration.get(context).scaledMaximumFlingVelocity

    private var lastTouchX = 0f
    private var lastTouchY = 0f
    private var dragging = false
    private var velocityTracker: android.view.VelocityTracker? = null

    /** Total scrollable content extent, in device pixels. Set by Rust
     *  from the grid metrics; bounds every scroll clamp below. */
    private var contentWidth = 0
    private var contentHeight = 0

    /** The last `scrollToDp`, in dp, until the grid has a viewport and
     *  content to land it in. `scrollTo` clamps at call time, so one
     *  requested in the flush that gave the grid its data (a schedule
     *  seeking to today as it opens) was clamped against a content size
     *  of 0 and the grid stayed at 0. Landed by `landPendingScroll`, the
     *  rule `GridMetrics::landed_offset` states for the other backends. */
    private var pendingScroll: FloatArray? = null

    /** Per-child content-space frames, parallel to the child list. */
    private val frames = HashMap<View, IntArray>()

    init {
        // Children are absolutely positioned across the full content
        // extent, so the grid's own viewport clip is what keeps the
        // off-window cells from painting outside it: its parent does not
        // clip it. A cell is not cut to its own bounds, as no other
        // container's child is.
        RustViewStyle.unclipped(this)
        RustViewStyle.contentClip(this, RustViewStyle.CLIP_DEFAULT)
        isChildrenDrawingOrderEnabled = false
    }

    fun setContentSize(w: Int, h: Int) {
        if (w == contentWidth && h == contentHeight) return
        contentWidth = w
        contentHeight = h
        // A shrink can leave the current offset past the new content
        // end; clamp before the next draw or the grid shows a blank
        // region it can't scroll back from.
        clampScroll()
        landPendingScroll()
        requestLayout()
    }

    /** Record a cell's content-space frame. Called by Rust right after
     *  `addView`, and again if metrics change under a mounted cell. */
    fun setCellFrame(child: View, x: Int, y: Int, w: Int, h: Int) {
        frames[child] = intArrayOf(x, y, w, h)
        child.measure(
            MeasureSpec.makeMeasureSpec(w, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(h, MeasureSpec.EXACTLY),
        )
        child.layout(x, y, x + w, y + h)
    }

    override fun onViewRemoved(child: View) {
        super.onViewRemoved(child)
        frames.remove(child)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        // The grid fills whatever box its parent gives it — its own
        // size is the VIEWPORT, never the content extent. Measuring to
        // the content would make a year-long schedule an infinitely
        // wide view and defeat the windowing.
        setMeasuredDimension(
            getDefaultSize(suggestedMinimumWidth, widthMeasureSpec),
            getDefaultSize(suggestedMinimumHeight, heightMeasureSpec),
        )
        for (i in 0 until childCount) {
            val child = getChildAt(i)
            val f = frames[child] ?: continue
            child.measure(
                MeasureSpec.makeMeasureSpec(f[2], MeasureSpec.EXACTLY),
                MeasureSpec.makeMeasureSpec(f[3], MeasureSpec.EXACTLY),
            )
        }
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        for (i in 0 until childCount) {
            val child = getChildAt(i)
            val f = frames[child] ?: continue
            child.layout(f[0], f[1], f[0] + f[2], f[1] + f[3])
        }
        // A size change means a new viewport, so the visible window
        // may have grown or shrunk on either axis.
        if (changed) nativeViewportChanged(nativePtr, width, height)
        landPendingScroll()
    }

    private fun maxScrollX() = (contentWidth - width).coerceAtLeast(0)
    private fun maxScrollY() = (contentHeight - height).coerceAtLeast(0)

    // `View.canScrollHorizontally/Vertically` and the scrollbars read
    // these. `View`'s defaults report a range equal to the extent (the
    // view's own size), so without them the grid answered "cannot
    // scroll" at every offset — and a parent that asks before taking a
    // gesture (androidx `SwipeRefreshLayout`'s `canChildScrollUp`) took
    // every downward drag of a scrolled grid as a pull-to-refresh.
    override fun computeHorizontalScrollRange(): Int = contentWidth.coerceAtLeast(width)
    override fun computeHorizontalScrollExtent(): Int = width
    override fun computeHorizontalScrollOffset(): Int = scrollX
    override fun computeVerticalScrollRange(): Int = contentHeight.coerceAtLeast(height)
    override fun computeVerticalScrollExtent(): Int = height
    override fun computeVerticalScrollOffset(): Int = scrollY

    private fun clampScroll() {
        val x = scrollX.coerceIn(0, maxScrollX())
        val y = scrollY.coerceIn(0, maxScrollY())
        if (x != scrollX || y != scrollY) scrollTo(x, y)
    }

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        if (!RustPointerEvents.takes(this, ev)) return false
        nestedScroll.before(ev)
        val handled = super.dispatchTouchEvent(ev)
        nestedScroll.after(ev)
        return handled
    }

    override fun onInterceptTouchEvent(ev: MotionEvent): Boolean {
        // Claim the gesture only once it exceeds the slop on EITHER
        // axis, so a tap on a cell still reaches the cell. Intercepting
        // on DOWN would make every cell unpressable. A scroller in a cell
        // that can take the drag gets it.
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                lastTouchX = ev.x
                lastTouchY = ev.y
                dragging = false
                scroller.forceFinished(true)
            }
            MotionEvent.ACTION_MOVE ->
                return !nestedScroll.innerTakes(ev, horizontal = true, vertical = true) && maybeStartDrag(ev)
        }
        return false
    }

    /** Claim the gesture once it passes the slop. Returns whether it is
     *  now ours. */
    private fun maybeStartDrag(ev: MotionEvent): Boolean {
        if (abs(ev.x - lastTouchX) <= touchSlop && abs(ev.y - lastTouchY) <= touchSlop) return false
        dragging = true
        // Stop an ancestor scroller from also acting on this gesture, now
        // or when the grid reaches its edge — the grid owns both axes.
        parent?.requestDisallowInterceptTouchEvent(true)
        return true
    }

    override fun onTouchEvent(ev: MotionEvent): Boolean {
        val tracker = velocityTracker ?: android.view.VelocityTracker.obtain().also {
            velocityTracker = it
        }
        tracker.addMovement(ev)

        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                lastTouchX = ev.x
                lastTouchY = ev.y
                dragging = false
                scroller.forceFinished(true)
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                // A touch no cell took comes straight here, not yet claimed.
                if (!dragging && !maybeStartDrag(ev)) return true
                val dx = (lastTouchX - ev.x).roundToInt()
                val dy = (lastTouchY - ev.y).roundToInt()
                lastTouchX = ev.x
                lastTouchY = ev.y
                if (dx != 0 || dy != 0) {
                    scrollTo(
                        (scrollX + dx).coerceIn(0, maxScrollX()),
                        (scrollY + dy).coerceIn(0, maxScrollY()),
                    )
                }
                return true
            }
            MotionEvent.ACTION_UP -> {
                tracker.computeCurrentVelocity(1000, maxFling.toFloat())
                val vx = -tracker.xVelocity
                val vy = -tracker.yVelocity
                if (abs(vx) > minFling || abs(vy) > minFling) {
                    scroller.fling(
                        scrollX, scrollY,
                        vx.roundToInt(), vy.roundToInt(),
                        0, maxScrollX(), 0, maxScrollY(),
                    )
                    postInvalidateOnAnimation()
                }
                releaseTracker()
                dragging = false
                return true
            }
            MotionEvent.ACTION_CANCEL -> {
                releaseTracker()
                dragging = false
                return true
            }
        }
        return super.onTouchEvent(ev)
    }

    private fun releaseTracker() {
        velocityTracker?.recycle()
        velocityTracker = null
    }

    override fun computeScroll() {
        if (scroller.computeScrollOffset()) {
            scrollTo(scroller.currX, scroller.currY)
            postInvalidateOnAnimation()
        }
    }

    override fun onScrollChanged(l: Int, t: Int, oldl: Int, oldt: Int) {
        super.onScrollChanged(l, t, oldl, oldt)
        // Rust re-windows here: this fires for drags, flings AND
        // programmatic `scrollTo`, so there is one notification path
        // rather than three.
        val density = resources.displayMetrics.density
        if (density <= 0f) return
        nativeOnScroll(nativePtr, l / density, t / density)
    }

    /** Programmatic scroll from `VirtualGridHandle`. Input is dp;
     *  `scrollTo` takes device pixels. */
    fun scrollToDp(x: Float, y: Float) {
        pendingScroll = floatArrayOf(x, y)
        landPendingScroll()
    }

    /** Scroll to the pending request, clamped to the content; it stays
     *  pending until the grid has both a viewport and a content size. */
    private fun landPendingScroll() {
        val p = pendingScroll ?: return
        val density = resources.displayMetrics.density
        if (density <= 0f) return
        scroller.forceFinished(true)
        scrollTo(
            (p[0] * density).roundToInt().coerceIn(0, maxScrollX()),
            (p[1] * density).roundToInt().coerceIn(0, maxScrollY()),
        )
        if (width > 0 && height > 0 && (contentWidth > 0 || contentHeight > 0)) {
            pendingScroll = null
        }
    }

    private external fun nativeOnScroll(ptr: Long, x: Float, y: Float)
    private external fun nativeViewportChanged(ptr: Long, widthPx: Int, heightPx: Int)
}
