package io.idealyst.runtime

import android.view.MotionEvent
import android.view.View
import kotlin.math.abs

/** A scroller the backend builds: it knows about the scrollers inside it. */
interface RustScroller {
    val nestedScroll: RustNestedScroll
}

/**
 * Which of two nested scrollers takes a drag: the inner one while it can move
 * the way the finger drags it, else the one around it. The scroller that takes
 * a drag keeps it until the finger lifts, so an inner scroller that reaches
 * its edge mid-drag stops there and the next drag moves the outer. This is
 * what a browser does with nested `overflow: auto` boxes.
 *
 * Android asks the other way round: every touch passes the OUTER scroller's
 * `onInterceptTouchEvent` first, and a stock `ScrollView` claims the drag
 * there at the same slop the inner one is waiting for, so the inner never
 * moves. `View.isNestedScrollingEnabled` settles that for a `ScrollView` in a
 * `ScrollView` only: `HorizontalScrollView`, `RecyclerView` and the runtime's
 * two-axis scrollers are not nested-scrolling parents.
 *
 * So each scroller announces itself to the scrollers around it as a touch goes
 * down through it ([before]), and each asks [innerTakes] before it claims a
 * drag. The announcement follows Android's own dispatch, so only scrollers
 * really under the finger count, not ones an overlay covers.
 */
class RustNestedScroll(private val view: View) {

    /** `overscroll_behavior: contain | none`: this scroller keeps a drag past
     *  its edge from the scrollers around it. */
    var contains = false

    /** The scrollers inside this one that the touch in flight passed through. */
    private val inner = ArrayList<RustNestedScroll>(0)
    private var downX = 0f
    private var downY = 0f

    /** Call first in `dispatchTouchEvent`. An outer scroller dispatches a down
     *  before an inner one, so clearing here never drops an announcement. */
    fun before(ev: MotionEvent) {
        if (ev.actionMasked != MotionEvent.ACTION_DOWN) return
        inner.clear()
        downX = ev.x
        downY = ev.y
        var parent = view.parent
        while (parent != null) {
            if (parent is RustScroller) parent.nestedScroll.inner.add(this)
            parent = parent.parent
        }
    }

    /** Call last in `dispatchTouchEvent`: a finished touch holds no views. */
    fun after(ev: MotionEvent) {
        when (ev.actionMasked) {
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> inner.clear()
        }
    }

    /**
     * Whether the drag [ev] belongs to a scroller inside this one, which must
     * then not claim it. [horizontal] and [vertical] say which axes this
     * scroller scrolls: movement along another axis is no contest.
     */
    fun innerTakes(ev: MotionEvent, horizontal: Boolean, vertical: Boolean): Boolean {
        if (inner.isEmpty()) return false
        var dx = if (horizontal) ev.x - downX else 0f
        var dy = if (vertical) ev.y - downY else 0f
        // A mostly straight drag is along its axis alone, so a small sideways
        // drift does not hand a two-axis scroller's drag to a list inside it.
        if (abs(dx) > abs(dy) * DIRECTIONAL_LOCK_RATIO) dy = 0f
        else if (abs(dy) > abs(dx) * DIRECTIONAL_LOCK_RATIO) dx = 0f
        return inner.any { it.keeps(dx, dy) }
    }

    /** Whether this scroller moves with a drag of ([dx], [dy]), or holds on
     *  to it at its edge. Content follows the finger: a drag up scrolls
     *  toward the end. */
    private fun keeps(dx: Float, dy: Float): Boolean =
        (dx != 0f && scrolls(dx, view::canScrollHorizontally)) ||
            (dy != 0f && scrolls(dy, view::canScrollVertically))

    private inline fun scrolls(drag: Float, canScroll: (Int) -> Boolean): Boolean {
        val towards = if (drag < 0f) 1 else -1
        return canScroll(towards) || (contains && canScroll(-towards))
    }

    companion object {
        /** A drag whose movement along one axis exceeds this multiple of the
         *  other runs along that axis alone: within ~26.6° (atan 1/2) of
         *  straight. */
        const val DIRECTIONAL_LOCK_RATIO = 2f
    }
}
