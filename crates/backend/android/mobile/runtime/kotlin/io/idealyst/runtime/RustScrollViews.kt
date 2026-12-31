package io.idealyst.runtime

import android.content.Context
import android.view.MotionEvent
import android.widget.HorizontalScrollView
import android.widget.ScrollView

/** The outer view of a vertical `scroll_view`: the stock scroller, leaving a
 *  drag to a scroller inside it that can take it ([RustNestedScroll]). */
class RustScrollView(context: Context) : ScrollView(context), RustScroller {
    override val nestedScroll = RustNestedScroll(this)

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        nestedScroll.before(ev)
        val handled = super.dispatchTouchEvent(ev)
        nestedScroll.after(ev)
        return handled
    }

    override fun onInterceptTouchEvent(ev: MotionEvent): Boolean {
        if (ev.actionMasked == MotionEvent.ACTION_MOVE &&
            nestedScroll.innerTakes(ev, horizontal = false, vertical = true)
        ) {
            return false
        }
        return super.onInterceptTouchEvent(ev)
    }
}

/** The outer view of a horizontal `scroll_view`, as [RustScrollView]. */
open class RustHorizontalScrollView(context: Context) : HorizontalScrollView(context), RustScroller {
    final override val nestedScroll = RustNestedScroll(this)

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        nestedScroll.before(ev)
        val handled = super.dispatchTouchEvent(ev)
        nestedScroll.after(ev)
        return handled
    }

    override fun onInterceptTouchEvent(ev: MotionEvent): Boolean {
        if (ev.actionMasked == MotionEvent.ACTION_MOVE &&
            nestedScroll.innerTakes(ev, horizontal = true, vertical = false)
        ) {
            return false
        }
        return super.onInterceptTouchEvent(ev)
    }
}
