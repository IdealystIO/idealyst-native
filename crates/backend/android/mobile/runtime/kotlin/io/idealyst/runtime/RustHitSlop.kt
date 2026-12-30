package io.idealyst.runtime

import android.graphics.Matrix
import android.view.MotionEvent
import android.view.MotionEvent.PointerCoords
import android.view.MotionEvent.PointerProperties
import android.view.SurfaceView
import android.view.TextureView
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.Window
import android.webkit.WebView
import android.widget.AbsListView
import android.widget.CompoundButton
import android.widget.EditText
import android.widget.SeekBar
import androidx.drawerlayout.widget.DrawerLayout
import java.util.IdentityHashMap
import java.util.WeakHashMap

/**
 * Hit slop: a press that lands just past a control's box goes to the control
 * (`StyleRules::hit_slop_*`, `min_hit_size`). The rules live in Rust
 * (`runtime_shared::touch::hit_slop::resolve`, run over this backend's facts
 * by `hit_slop_policy.rs`); this file answers the questions about the view
 * tree, and rebuilds the touch events of a press that went through slop.
 *
 * # One resolution per press
 *
 * [RustActivityWindowCallback] calls [prepare] for every touch event of the
 * window. On a primary pointer's down, with at least one view registered,
 * [prepare] asks Rust through [nativeResolve]. Rust calls back into [walk],
 * [candidates] and [ancestors] while it decides, all within that one call.
 * With no view registered there is no call at all, and a move, up or cancel
 * never asks. Nodes cross to Rust as small integers ([handle]) that mean
 * something only during that resolution, so no view reference is kept.
 *
 * # The remap of a slop press
 *
 * An answer is a [PointerShift] for that pointer, kept until the pointer's up
 * or the gesture's cancel (a down starts a gesture and discards what an
 * interrupted one left). Each event of the gesture is rebuilt with that
 * pointer's coordinates remapped, so Android's own dispatch, press state,
 * focus, long press and the interception of an ancestor scroller run as for
 * a press on the box. A second finger resolves on its own down. Every
 * attribute of the event carries over except the display and the touch
 * classification, which `MotionEvent.obtain` can't copy before API 29 and 30;
 * the raw coordinates are the remapped ones.
 *
 * What the app hears is the finger's real position: [localDelta] gives
 * [RustTouchListener] and [RustPressDownLayout] the difference to take off.
 *
 * # Registry
 *
 * [setSlop], [clearSlop], [markTouchOwner] and [setPointerEvents] are called
 * from the style and install paths in `imp/hit_slop.rs`. The slop numbers sit
 * in a weak map keyed by view identity: nothing keeps a view alive, and a
 * recycled address in Rust can never hand a new view an old one's numbers.
 *
 * # The walk
 *
 * [walk] mirrors how `ViewGroup.dispatchTouchEvent` picks the target: a
 * parent offers the touch to its children from the highest `View.z` to the
 * lowest (ties from the last child to the first), a child receives it when
 * it is visible (or animating) and the point, mapped through the child's
 * inverse matrix and the parent's scroll, is inside its bounds. The list is
 * in that order, parent first, with each view's depth; which view ends up
 * with the touch is decided in Rust. A custom child drawing order
 * (`isChildrenDrawingOrderEnabled`, protected) isn't consulted.
 *
 * UI thread only.
 */
object RustHitSlop {
    // What `hit_slop_policy::ViewFacts` reads: the same values.
    const val CLICKABLE = 1
    const val EDIT_TEXT = 2
    const val TOUCH_LISTENER = 4
    const val SLIDER = 8
    const val SCROLLER = 16
    const val EMBEDDED = 32
    const val CLIPS_OUTLINE = 64
    const val PASSIVE = 128
    const val SCROLLS_X = 256
    const val SCROLLS_Y = 512
    const val FOCUS_TARGET = 1024
    const val PRESS_ACTION = 2048
    const val SURFACE = 4096
    const val KEEPS_KEYBOARD = 8192

    /** `hit_slop_policy::ExplicitPointerEvents` codes (0 is unset). */
    const val POINTER_EVENTS_AUTO = 1
    const val POINTER_EVENTS_NONE = 2

    /** `View.setTag` keys; like [RustKeyboardDismiss]'s, above the range the
     *  framework reserves. */
    private const val TAG_TOUCH_OWNER = 0x1DEAF0C6
    private const val TAG_POINTER_EVENTS = 0x1DEAF0C7
    private const val TAG_PASSIVE = 0x1DEAF0C8
    private const val TAG_SURFACE = 0x1DEAF0C9
    private const val TAG_KEEPS_KEYBOARD = 0x1DEAF0CA

    /** Views whose style asks for slop: top, right, bottom, left, min size,
     *  in dp. */
    private val slops = WeakHashMap<View, FloatArray>()

    private val shifts = PointerShifts()

    /** Whether the views are hearing the event being dispatched now, which is
     *  the one [prepare] rebuilt. */
    private var viewsHearRemapped = false

    // The resolution in progress.
    private var decor: View? = null
    private val handles = ArrayList<View>()
    private val handleOf = IdentityHashMap<View, Int>()

    // ---- Registry (called from Rust) ------------------------------------

    /** The view's tap area, in dp. */
    @JvmStatic
    fun setSlop(view: View, top: Float, right: Float, bottom: Float, left: Float, min: Float) {
        slops[view] = floatArrayOf(top, right, bottom, left, min)
    }

    @JvmStatic
    fun clearSlop(view: View) {
        slops.remove(view)
    }

    /** The view was given a `RustTouchListener`: it owns the press. */
    @JvmStatic
    fun markTouchOwner(view: View) {
        view.setTag(TAG_TOUCH_OWNER, true)
    }

    /** The view is a host that fills the window without being a hit target
     *  (a portal container): it is never the hit itself, its children are. */
    @JvmStatic
    fun markPassive(view: View) {
        view.setTag(TAG_PASSIVE, true)
    }

    /** A pressable that only swallows taps (a dialog surface, a backdrop's
     *  hit area): a tap on it puts the keyboard away like one on blank
     *  space. */
    @JvmStatic
    fun markSurface(view: View) {
        view.setTag(TAG_SURFACE, true)
    }

    /** `view(keeps_keyboard = true)`: a tap on it or anything in it leaves
     *  the soft keyboard up. */
    @JvmStatic
    fun markKeepsKeyboard(view: View) {
        view.setTag(TAG_KEEPS_KEYBOARD, true)
    }

    /** The view's own `pointer_events` ([POINTER_EVENTS_AUTO],
     *  [POINTER_EVENTS_NONE]; 0 clears). Read by [walk] only: this backend
     *  doesn't act on the style anywhere else. */
    @JvmStatic
    fun setPointerEvents(view: View, code: Int) {
        view.setTag(TAG_POINTER_EVENTS, if (code == 0) null else code)
    }

    // ---- The window callback --------------------------------------------

    /**
     * The event the window's views and the keyboard-dismiss tap check hear:
     * [event] itself, or a rebuilt copy while any pointer of the gesture goes
     * through slop (the caller passes it to [dispatch] and [finish], and must
     * not recycle it).
     */
    @JvmStatic
    fun prepare(window: Window, event: MotionEvent): MotionEvent {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                // A gesture starts here: whatever an interrupted one left is gone.
                shifts.clear()
                if (!slops.isEmpty()) begin(window, event, event.actionIndex)
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                if (!slops.isEmpty()) begin(window, event, event.actionIndex)
            }
        }
        return if (shifts.isEmpty()) event else rebuild(event)
    }

    /** Hand [routed] (from [prepare]) to [base], the window's views. */
    @JvmStatic
    fun dispatch(routed: MotionEvent, base: Window.Callback): Boolean {
        viewsHearRemapped = !shifts.isEmpty()
        try {
            return base.dispatchTouchEvent(routed)
        } finally {
            viewsHearRemapped = false
        }
    }

    /**
     * After [event] was dispatched, however that ended: free the rebuilt copy
     * and end what the event ends. A pointer's remap ends with that pointer's
     * up; a cancel ends every one.
     */
    @JvmStatic
    fun finish(event: MotionEvent, routed: MotionEvent) {
        if (routed !== event) routed.recycle()
        when (event.actionMasked) {
            MotionEvent.ACTION_POINTER_UP -> shifts.remove(event.getPointerId(event.actionIndex))
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> shifts.clear()
        }
    }

    /**
     * How far the position [view] reads from the event being dispatched is
     * from the finger's, in the view's own px, for pointer [pointerId]:
     * add it to what `getX`/`getY` say. False (and [out] untouched) for a
     * press that doesn't go through slop, which is every one outside a
     * rebuilt event.
     */
    @JvmStatic
    fun localDelta(view: View, pointerId: Int, out: FloatArray): Boolean {
        if (!viewsHearRemapped) return false
        val shift = shifts.get(pointerId) ?: return false
        out[0] = shift.deltaX
        out[1] = shift.deltaY
        toLocalVector(view, out)
        return true
    }

    /** A vector in window space → [view]'s space: each ancestor's inverse
     *  matrix from the top down, then the view's own. */
    private fun toLocalVector(view: View, v: FloatArray) {
        (view.parent as? View)?.let { toLocalVector(it, v) }
        val m = view.matrix
        if (!m.isIdentity) {
            val inverse = Matrix()
            if (m.invert(inverse)) inverse.mapVectors(v)
        }
    }

    private fun begin(window: Window, event: MotionEvent, index: Int) {
        val root = window.decorView
        val density = root.resources.displayMetrics.density
        decor = root
        val answer = try {
            nativeResolve(
                event.getX(index),
                event.getY(index),
                density,
                event.getToolType(index),
                event.buttonState,
            )
        } finally {
            decor = null
            handles.clear()
            handleOf.clear()
        }
        if (answer == null) return
        val touchSlop = ViewConfiguration.get(root.context).scaledTouchSlop.toFloat()
        shifts.put(
            event.getPointerId(index),
            PointerShift(
                answer[0], answer[1],
                answer[2], answer[3], answer[4], answer[5],
                answer[6], answer[7], answer[8], answer[9],
                answer[10] != 0f, answer[11] != 0f,
                touchSlop,
            ),
        )
    }

    /** A copy of [event] with every remapped pointer's coordinates moved,
     *  history included. `getX` of the copy is the mapped window point and
     *  `getRawX` the mapped screen point: `MotionEvent.obtain` takes window
     *  coordinates and makes the raw ones equal to them, so the window's
     *  offset on the screen (split screen, freeform) is added going in and
     *  taken off again with `offsetLocation`, which moves only `getX`. */
    private fun rebuild(event: MotionEvent): MotionEvent {
        val offsetX = event.rawX - event.getX(0)
        val offsetY = event.rawY - event.getY(0)
        val count = event.pointerCount
        val props = Array(count) { PointerProperties() }
        for (i in 0 until count) event.getPointerProperties(i, props[i])
        val history = event.historySize
        // Sample `history` is the event's current one.
        fun samples(sample: Int): Array<PointerCoords> {
            val coords = Array(count) { PointerCoords() }
            for (i in 0 until count) {
                if (sample < history) event.getHistoricalPointerCoords(i, sample, coords[i])
                else event.getPointerCoords(i, coords[i])
                val shift = shifts.get(props[i].id)
                val realX = coords[i].x
                val realY = coords[i].y
                val mappedX = shift?.mapX(realX) ?: realX
                val mappedY = shift?.mapY(realY) ?: realY
                coords[i].x = mappedX + offsetX
                coords[i].y = mappedY + offsetY
                if (shift != null && sample == history) shift.setDelta(realX - mappedX, realY - mappedY)
            }
            return coords
        }
        fun timeOf(sample: Int) = if (sample < history) event.getHistoricalEventTime(sample) else event.eventTime
        val out = MotionEvent.obtain(
            event.downTime, timeOf(0), event.action, count, props, samples(0),
            event.metaState, event.buttonState, event.xPrecision, event.yPrecision,
            event.deviceId, event.edgeFlags, event.source, event.flags,
        )
        for (s in 1..history) out.addBatch(timeOf(s), samples(s), event.metaState)
        out.offsetLocation(-offsetX, -offsetY)
        return out
    }

    // ---- Answers for Rust's resolution ---------------------------------------

    /** Small integers stand for the views of one resolution. */
    private fun handle(view: View): Int =
        handleOf.getOrPut(view) {
            handles.add(view)
            handles.size - 1
        }

    private fun factsOf(view: View): Int {
        var f = 0
        if (view.isClickable || view.isLongClickable || view is CompoundButton) f = f or CLICKABLE
        if (view is EditText) f = f or EDIT_TEXT
        if (view.getTag(TAG_TOUCH_OWNER) != null) f = f or TOUCH_LISTENER
        if (view is SeekBar) f = f or SLIDER
        if (RustViewStyle.clipsByDefault(view) || view is AbsListView) f = f or SCROLLER
        if (view is WebView || view is SurfaceView || view is TextureView) f = f or EMBEDDED
        if (view.clipToOutline) f = f or CLIPS_OUTLINE
        // A plain `View` is a backdrop (status or navigation bar background,
        // a shield): it fills a window edge and takes no press.
        if (view.getTag(TAG_PASSIVE) != null || view.javaClass == View::class.java) f = f or PASSIVE
        if (canTakeDrag(view, horizontal = true)) f = f or SCROLLS_X
        if (canTakeDrag(view, horizontal = false)) f = f or SCROLLS_Y
        if (view is RustView && view.isFocusTarget()) f = f or FOCUS_TARGET
        if (view.hasOnClickListeners() || view is CompoundButton) f = f or PRESS_ACTION
        if (view.getTag(TAG_SURFACE) != null) f = f or SURFACE
        if (view.getTag(TAG_KEEPS_KEYBOARD) != null) f = f or KEEPS_KEYBOARD
        return f
    }

    /** Whether the view can take over a drag on one axis from a gesture
     *  that starts on a view beneath it: a scroller that can scroll that
     *  way, a drawer (sideways), a pull-to-refresh container (vertically). */
    private fun canTakeDrag(view: View, horizontal: Boolean): Boolean {
        if (horizontal) {
            if (view.canScrollHorizontally(-1) || view.canScrollHorizontally(1)) return true
            return view is DrawerLayout
        }
        if (view.canScrollVertically(-1) || view.canScrollVertically(1)) return true
        return view.javaClass.name.endsWith("SwipeRefreshLayout")
    }

    private fun pointerEventsOf(view: View): Int = (view.getTag(TAG_POINTER_EVENTS) as? Int) ?: 0

    /**
     * The views whose box holds the window point ([x], [y]) in px, in the
     * order the touch is offered to them: four ints each (handle, depth,
     * facts, explicit `pointer_events`).
     */
    @JvmStatic
    fun walk(x: Float, y: Float): IntArray {
        val root = decor ?: return IntArray(0)
        val out = IntList()
        if (x >= 0f && y >= 0f && x < root.width && y < root.height) visit(root, x, y, 0, out)
        return out.toArray()
    }

    /** [walk] outside a resolution, for [RustKeyboardDismiss]: the views at
     *  the window point ([x], [y]). */
    fun walkAt(window: Window, x: Float, y: Float): IntArray {
        decor = window.decorView
        try {
            return walk(x, y)
        } finally {
            decor = null
            handles.clear()
            handleOf.clear()
        }
    }

    private fun visit(view: View, x: Float, y: Float, depth: Int, out: IntList) {
        out.add(handle(view))
        out.add(depth)
        out.add(factsOf(view))
        out.add(pointerEventsOf(view))
        if (view !is ViewGroup) return
        val count = view.childCount
        val order = dispatchOrder(view, count)
        val point = FloatArray(2)
        for (k in count - 1 downTo 0) {
            val child = view.getChildAt(order?.get(k) ?: k)
            if (child.visibility != View.VISIBLE && child.animation == null) continue
            point[0] = x + view.scrollX - child.left
            point[1] = y + view.scrollY - child.top
            val m = child.matrix
            if (!m.isIdentity) {
                val inverse = Matrix()
                if (!m.invert(inverse)) continue
                inverse.mapPoints(point)
            }
            if (point[0] < 0f || point[1] < 0f || point[0] >= child.width || point[1] >= child.height) continue
            visit(child, point[0], point[1], depth + 1, out)
        }
    }

    /** Child indices from the lowest `View.z` to the highest, ties in child
     *  order, as `ViewGroup` sorts them; null when every child's z is 0. */
    private fun dispatchOrder(group: ViewGroup, count: Int): IntArray? {
        var anyZ = false
        for (i in 0 until count) {
            if (group.getChildAt(i).z != 0f) {
                anyZ = true
                break
            }
        }
        if (!anyZ) return null
        val order = IntArray(count) { it }
        for (i in 1 until count) {
            val current = order[i]
            val z = group.getChildAt(current).z
            var j = i
            while (j > 0 && group.getChildAt(order[j - 1]).z > z) {
                order[j] = order[j - 1]
                j--
            }
            order[j] = current
        }
        return order
    }

    /**
     * Registered views that could take a press near the window point
     * ([x], [y]) in px: attached to this window, shown, and within [reachPx]
     * of the point. Eleven floats each: handle, facts, the box
     * (x, y, width, height, px), then the slop (top, right, bottom, left,
     * min size, dp).
     */
    @JvmStatic
    fun candidates(x: Float, y: Float, reachPx: Float): FloatArray {
        val root = decor ?: return FloatArray(0)
        val out = FloatList()
        val box = FloatArray(4)
        for ((view, slop) in slops) {
            if (!view.isAttachedToWindow || view.rootView !== root || !view.isShown) continue
            boundsInWindow(view, box)
            if (x < box[0] - reachPx || x > box[0] + box[2] + reachPx) continue
            if (y < box[1] - reachPx || y > box[1] + box[3] + reachPx) continue
            out.add(handle(view).toFloat())
            out.add(factsOf(view).toFloat())
            for (v in box) out.add(v)
            for (v in slop) out.add(v)
        }
        return out.toArray()
    }

    /**
     * The ancestors of the view with [handle], nearest first, up to and
     * including the window's decor view: six floats each (handle, facts, the
     * box as in [candidates]).
     */
    @JvmStatic
    fun ancestors(handle: Int): FloatArray {
        val root = decor ?: return FloatArray(0)
        val view = handles.getOrNull(handle) ?: return FloatArray(0)
        val out = FloatList()
        val box = FloatArray(4)
        var parent = view.parent
        while (parent is View) {
            boundsInWindow(parent, box)
            out.add(handle(parent).toFloat())
            out.add(factsOf(parent).toFloat())
            for (v in box) out.add(v)
            if (parent === root) break
            parent = parent.parent
        }
        return out.toArray()
    }

    /** [view]'s box in window px, as x, y, width, height: its corners carried
     *  up through each ancestor's matrix and scroll, then bounded. */
    private fun boundsInWindow(view: View, out: FloatArray) {
        val c = floatArrayOf(0f, 0f, view.width.toFloat(), 0f, 0f, view.height.toFloat(), view.width.toFloat(), view.height.toFloat())
        var v: View = view
        while (true) {
            val m = v.matrix
            if (!m.isIdentity) m.mapPoints(c)
            val parent = v.parent as? ViewGroup ?: break
            val dx = (v.left - parent.scrollX).toFloat()
            val dy = (v.top - parent.scrollY).toFloat()
            for (i in 0 until 8 step 2) {
                c[i] += dx
                c[i + 1] += dy
            }
            v = parent
        }
        var minX = c[0]
        var maxX = c[0]
        var minY = c[1]
        var maxY = c[1]
        for (i in 2 until 8 step 2) {
            minX = minOf(minX, c[i])
            maxX = maxOf(maxX, c[i])
            minY = minOf(minY, c[i + 1])
            maxY = maxOf(maxY, c[i + 1])
        }
        out[0] = minX
        out[1] = minY
        out[2] = maxX - minX
        out[3] = maxY - minY
    }

    /**
     * Rust runs the rules (`imp/jni_exports.rs`): the answer is null when the
     * press goes to the ordinary hit test, else the remap of this pointer in
     * window px: x and y to add, the tap area's left, top, right and bottom,
     * the view's own left, top, right and bottom.
     */
    @JvmStatic
    external fun nativeResolve(x: Float, y: Float, density: Float, toolType: Int, buttonState: Int): FloatArray?
}

/**
 * One pointer's remap, in window px. Per axis, with the finger at `v`:
 *
 * - inside the tap area, `v + shift`, held inside the view's box (and less
 *   than the touch slop past it), so the press stays down wherever in the
 *   tap area the finger goes;
 * - outside it, a point beyond the box plus the touch slop, so the press
 *   ends, whatever the tap area is next to the touch slop.
 *
 * `View.onTouchEvent` drops the pressed state when a move leaves its box by
 * more than the touch slop, and a release completes only while pressed: the
 * remap makes that mean "left the tap area". The same arithmetic, stated in
 * Rust, is tested in `hit_slop_policy.rs` (`shift_model`).
 */
internal class PointerShift(
    private val dx: Float,
    private val dy: Float,
    private val tapLeft: Float,
    private val tapTop: Float,
    private val tapRight: Float,
    private val tapBottom: Float,
    private val ownLeft: Float,
    private val ownTop: Float,
    private val ownRight: Float,
    private val ownBottom: Float,
    /** An ancestor can take a drag on this axis, so the whole gesture keeps
     *  the plain shift there: a scroll that starts in the reach follows the
     *  finger. Decided once, at the down. */
    private val freeX: Boolean,
    private val freeY: Boolean,
    private val touchSlop: Float,
) {
    /** Finger minus remapped point, of the latest event [RustHitSlop.prepare]
     *  rebuilt. */
    var deltaX = 0f
        private set
    var deltaY = 0f
        private set

    fun setDelta(x: Float, y: Float) {
        deltaX = x
        deltaY = y
    }

    fun mapX(x: Float): Float = axis(x, dx, freeX, tapLeft, tapRight, ownLeft, ownRight, touchSlop)

    fun mapY(y: Float): Float = axis(y, dy, freeY, tapTop, tapBottom, ownTop, ownBottom, touchSlop)

    private fun axis(
        v: Float, shift: Float, free: Boolean, tapLo: Float, tapHi: Float, ownLo: Float, ownHi: Float, touchSlop: Float,
    ): Float {
        if (free) return v + shift
        val inside = maxOf(touchSlop - 1f, 0f)
        return if (v < tapLo) {
            minOf(v, ownLo - touchSlop - 1f)
        } else if (v >= tapHi) {
            maxOf(v, ownHi + touchSlop + 1f)
        } else {
            minOf(maxOf(v + shift, ownLo - inside), ownHi + inside)
        }
    }
}

/** The pointers of the gesture in progress that go through a remap, by
 *  pointer id. */
internal class PointerShifts {
    private val byId = HashMap<Int, PointerShift>()

    fun isEmpty() = byId.isEmpty()

    fun get(id: Int): PointerShift? = byId[id]

    fun put(id: Int, shift: PointerShift) {
        byId[id] = shift
    }

    fun remove(id: Int) {
        byId.remove(id)
    }

    fun clear() = byId.clear()
}

private class IntList {
    private var data = IntArray(64)
    private var size = 0

    fun add(v: Int) {
        if (size == data.size) data = data.copyOf(size * 2)
        data[size++] = v
    }

    fun toArray(): IntArray = data.copyOf(size)
}

private class FloatList {
    private var data = FloatArray(64)
    private var size = 0

    fun add(v: Float) {
        if (size == data.size) data = data.copyOf(size * 2)
        data[size++] = v
    }

    fun toArray(): FloatArray = data.copyOf(size)
}
