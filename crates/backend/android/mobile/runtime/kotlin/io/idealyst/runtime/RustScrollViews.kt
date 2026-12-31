package io.idealyst.runtime

import android.content.Context
import android.view.MotionEvent
import android.widget.HorizontalScrollView
import android.widget.ScrollView

// The stock scrollers answer `canScrollVertically` / `-Horizontally` from a
// scroll range that is the content's far edge, but drag and clamp by the
// content's size plus the scroller's padding. The two differ when the content
// is offset by a margin (the check then reports more to scroll at the end, so
// no scroller around this one ever got the drag, #4336) or when the scroller
// has trailing padding (it reports the end early). The overrides below give
// the check, and the scrollbar, the range the scroller really moves over.

/** The outer view of a vertical `scroll_view`: the stock scroller, leaving a
 *  drag to a scroller inside it that can take it ([RustNestedScroll]). */
class RustScrollView(context: Context) : ScrollView(context), RustScroller {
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
        if (ev.actionMasked == MotionEvent.ACTION_MOVE &&
            nestedScroll.innerTakes(ev, horizontal = false, vertical = true)
        ) {
            return false
        }
        return super.onInterceptTouchEvent(ev)
    }

    // `super` is the content's bottom edge, adjusted for overscroll.
    override fun computeVerticalScrollRange(): Int {
        val content = getChildAt(0) ?: return super.computeVerticalScrollRange()
        return super.computeVerticalScrollRange() - content.top + paddingTop + paddingBottom
    }
}

/** The outer view of a horizontal `scroll_view`, as [RustScrollView]. */
open class RustHorizontalScrollView(context: Context) : HorizontalScrollView(context), RustScroller {
    final override val nestedScroll = RustNestedScroll(this)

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
        if (ev.actionMasked == MotionEvent.ACTION_MOVE &&
            nestedScroll.innerTakes(ev, horizontal = true, vertical = false)
        ) {
            return false
        }
        return super.onInterceptTouchEvent(ev)
    }
    override fun computeHorizontalScrollRange(): Int {
        val content = getChildAt(0) ?: return super.computeHorizontalScrollRange()
        return super.computeHorizontalScrollRange() - content.left + paddingLeft + paddingRight
    }
}
