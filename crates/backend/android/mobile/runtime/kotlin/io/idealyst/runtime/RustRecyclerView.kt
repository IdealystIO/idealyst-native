package io.idealyst.runtime

import android.content.Context
import android.view.MotionEvent
import androidx.recyclerview.widget.RecyclerView

/**
 * The `virtualizer`'s list: the stock one, leaving a drag to a scroller inside
 * one of its rows that can take it ([RustNestedScroll]).
 *
 * A list also announces itself through Android's nested scrolling, which
 * `RecyclerView` has on by default, so one inside a vertical `scroll_view`
 * passes on the rest of a drag that reaches its edge.
 */
class RustRecyclerView(context: Context) : RecyclerView(context), RustScroller {
    override val nestedScroll = RustNestedScroll(this)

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
        if (ev.actionMasked == MotionEvent.ACTION_MOVE) {
            val manager = layoutManager
            if (manager != null &&
                nestedScroll.innerTakes(ev, manager.canScrollHorizontally(), manager.canScrollVertically())
            ) {
                return false
            }
        }
        return super.onInterceptTouchEvent(ev)
    }
}
