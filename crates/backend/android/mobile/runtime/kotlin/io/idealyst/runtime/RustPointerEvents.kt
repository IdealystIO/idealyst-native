package io.idealyst.runtime

import android.content.Context
import android.graphics.Matrix
import android.view.MotionEvent
import android.view.TextureView
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.ProgressBar
import android.widget.SeekBar
import android.widget.Switch

/**
 * `StyleRules::pointer_events`, with CSS semantics: `none` makes a view and
 * its subtree hit-transparent, a descendant with explicit `auto` turns itself
 * and its own subtree back on, and the nearest explicit value up the parent
 * chain wins. Android has no such property (`setEnabled` and `setClickable`
 * don't let a touch through, and neither can turn a child back on), so every
 * view class the backend builds asks here before it takes a gesture:
 *
 * ```
 * override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
 *     RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)
 * ```
 *
 * A `false` from `dispatchTouchEvent` on the down is Android's own "not
 * mine": the parent offers the touch to the sibling underneath, and the view
 * hears nothing more of the gesture, so it gets no press, pressed state,
 * `on_touch`, scroll or focus. A `none` view with an `auto` descendant under
 * the point passes the down on to its children; each decides for itself, and
 * the `auto` one takes it. If that descendant handles no press, the event
 * reaches its ancestors' handlers, as a click bubbles on web.
 *
 * The same verdict applies to mouse hover and the wheel
 * ([takesGeneric]). Keys, focus traversal and accessibility actions are not
 * pointer events and are untouched.
 *
 * A view class that isn't the backend's (an SDK's or third-party native view)
 * doesn't ask, so its *own* `none` has no effect; a `none` ancestor still
 * covers it. A new view class the backend builds must ask, which
 * `pointer_events_policy.rs` checks against the sources.
 *
 * UI thread only.
 */
object RustPointerEvents {
    /** `pointer_events_policy::ExplicitPointerEvents` codes (0 is unset). */
    const val AUTO = 1
    const val NONE = 2

    /** A `View.setTag` key, above the range the framework reserves. */
    private const val TAG = 0x1DEAF0C7

    /** Whether any view was ever given a value: until then no dispatch walks
     *  the parent chain. */
    private var declared = false

    /** The view's own `pointer_events` ([AUTO], [NONE]; 0 clears). Called
     *  from the style path (`imp/pointer_events.rs`). */
    @JvmStatic
    fun setPointerEvents(view: View, code: Int) {
        if (code != 0) declared = true
        view.setTag(TAG, if (code == 0) null else code)
    }

    /** The view's own explicit value, 0 when unset. */
    fun explicit(view: View): Int = (view.getTag(TAG) as? Int) ?: 0

    /** Whether [view] takes the gesture [event] starts. Only a down decides:
     *  the view that took it keeps the gesture. */
    fun takes(view: View, event: MotionEvent): Boolean =
        !declared || event.actionMasked != MotionEvent.ACTION_DOWN || hits(view, event.x, event.y)

    /** [takes] for a hover or wheel event. A hover exit always goes through,
     *  so a view that turned `none` under the pointer still hears it leave. */
    fun takesGeneric(view: View, event: MotionEvent): Boolean {
        if (!declared) return true
        return when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE, MotionEvent.ACTION_SCROLL ->
                hits(view, event.x, event.y)
            else -> true
        }
    }

    /** Whether a pointer at ([x], [y]), in [view]'s coordinates, is for [view]
     *  or something in it. */
    private fun hits(view: View, x: Float, y: Float): Boolean =
        effective(view) != NONE || (view is ViewGroup && autoWithin(view, x, y))

    /** The nearest explicit value from [view] up. */
    private fun effective(view: View): Int {
        var current: View? = view
        while (current != null) {
            val own = explicit(current)
            if (own != 0) return own
            current = current.parent as? View
        }
        return 0
    }

    /** Whether an explicit `auto` descendant of [group] is under the point,
     *  mapped into each child as `ViewGroup` dispatch maps it. */
    private fun autoWithin(group: ViewGroup, x: Float, y: Float): Boolean {
        for (i in 0 until group.childCount) {
            val child = group.getChildAt(i)
            if (child.visibility != View.VISIBLE && child.animation == null) continue
            val point = floatArrayOf(x + group.scrollX - child.left, y + group.scrollY - child.top)
            val matrix = child.matrix
            if (!matrix.isIdentity) {
                val inverse = Matrix()
                if (!matrix.invert(inverse)) continue
                inverse.mapPoints(point)
            }
            if (point[0] < 0f || point[1] < 0f || point[0] >= child.width || point[1] >= child.height) continue
            if (explicit(child) == AUTO) return true
            if (child is ViewGroup && autoWithin(child, point[0], point[1])) return true
        }
        return false
    }
}

// The stock views the backend would otherwise build directly, each asking
// [RustPointerEvents].

/** A plain container: a portal's full-window overlay, a scroll view's
 *  content, a navigator's host, and a `link` ([RustLinkLayout]). */
open class RustFrameLayout(context: Context) : FrameLayout(context) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)
}

/** A `toggle`. */
class RustSwitch(context: Context) : Switch(context) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)
}

/** A `slider`. */
class RustSeekBar(context: Context) : SeekBar(context) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)
}

/** An `activity_indicator`. */
class RustProgressBar(context: Context) : ProgressBar(context) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)
}

/** An `image` or `icon`. */
class RustImageView(context: Context) : ImageView(context) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)
}

/** A `graphics` surface. */
class RustTextureView(context: Context) : TextureView(context) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)
}
