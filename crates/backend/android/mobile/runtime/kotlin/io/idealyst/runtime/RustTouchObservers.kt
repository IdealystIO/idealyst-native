package io.idealyst.runtime

import android.view.MotionEvent
import android.view.View

/**
 * Touch observers (`TouchResponse::observe` in runtime-shared's `touch`
 * module): a view whose `on_touch` watches a pointer without owning it hears
 * the pointer's later events before the view that owns it, and takes the
 * pointer over by consuming a move or the lift. The idea-ui Tooltip and
 * HoverCard triggers are the users: a long-press observes, so a short tap
 * still reaches a tappable row around the trigger.
 *
 * Android cannot do this through the view tree: a view whose listener returns
 * `false` for `ACTION_DOWN` is never a touch target, so it hears nothing more
 * of the gesture. So [RustTouchListener] registers the observer here when its
 * `Began` comes back observed, and [RustActivityWindowCallback] (the
 * window's `Window.Callback`, which sees every event of the window before any
 * view and keeps seeing them even when no view took the down) calls
 * [beforeDispatch] with each later event:
 *
 * - each observer of the event's pointers hears it first, deepest first (the
 *   order the down bubbled through them);
 * - if one consumes a move or the lift, it takes the pointer: the other
 *   observers hear `Cancelled`, and the views get an `ACTION_CANCEL` in place
 *   of the event, so the owner's `on_touch` hears `Cancelled` and a native
 *   control (a pressable, a scroll view) drops its press. Android's cancel is
 *   per gesture, so the views' other pointers end there too;
 * - from then to the gesture's end the views hear nothing more, and each
 *   taken pointer's events go to its taker alone.
 *
 * The same rule runs inline in the other backends (`TouchRouter` in
 * runtime-shared). UI thread only.
 */
internal object RustTouchObservers {
    private class Observer(val view: View, val listener: RustTouchListener)

    /** Pointer id → its observers, deepest first. */
    private val observers = HashMap<Int, MutableList<Observer>>()

    /** Pointer id → the observer that took it over. */
    private val taken = HashMap<Int, Observer>()

    /** Set once an observer took a pointer: the views were cancelled and
     *  hear nothing more of this gesture. */
    private var viewsCancelled = false

    /** [RustTouchListener]: `view`'s handler observed `pointerId`'s down. */
    fun add(pointerId: Int, view: View, listener: RustTouchListener) {
        observers.getOrPut(pointerId) { mutableListOf() }.add(Observer(view, listener))
    }

    /**
     * Route `event` (window coordinates) to observers before the views hear
     * it. [dispatch] is the window's own dispatch, used to deliver the
     * `ACTION_CANCEL` on a takeover. Returns `true` when the views must not
     * hear `event`.
     */
    fun beforeDispatch(event: MotionEvent, dispatch: (MotionEvent) -> Boolean): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                // A new gesture: anything left over lost its lift.
                observers.clear()
                taken.clear()
                viewsCancelled = false
                return false
            }
            MotionEvent.ACTION_POINTER_DOWN -> return viewsCancelled
            MotionEvent.ACTION_MOVE -> {
                for (i in 0 until event.pointerCount) {
                    route(event, i, RustTouchListener.PHASE_MOVED, dispatch)
                }
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                val i = event.actionIndex
                route(event, i, RustTouchListener.PHASE_ENDED, dispatch)
                val id = event.getPointerId(i)
                observers.remove(id)
                taken.remove(id)
            }
            MotionEvent.ACTION_CANCEL -> {
                for ((id, list) in observers) {
                    for (o in list) deliver(o, event, indexOf(event, id), RustTouchListener.PHASE_CANCELLED)
                }
                for ((id, o) in taken) deliver(o, event, indexOf(event, id), RustTouchListener.PHASE_CANCELLED)
                observers.clear()
                taken.clear()
            }
            else -> return false
        }
        val skipViews = viewsCancelled
        if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
            viewsCancelled = false
        }
        return skipViews
    }

    private fun route(event: MotionEvent, index: Int, phase: Int, dispatch: (MotionEvent) -> Boolean) {
        val id = event.getPointerId(index)
        taken[id]?.let { deliver(it, event, index, phase); return }
        val list = observers[id] ?: return
        for (o in list.toList()) {
            val resp = deliver(o, event, index, phase)
            if (resp and RustTouchListener.RESP_CONSUMED != 0) {
                takeOver(id, o, event, index, phase, dispatch)
                return
            }
        }
    }

    /** [taker] consumed `phase` of pointer `id`: it owns the pointer now. */
    private fun takeOver(
        id: Int,
        taker: Observer,
        event: MotionEvent,
        index: Int,
        phase: Int,
        dispatch: (MotionEvent) -> Boolean,
    ) {
        val rest = observers.remove(id).orEmpty().filter { it !== taker }
        for (o in rest) deliver(o, event, index, RustTouchListener.PHASE_CANCELLED)
        if (!viewsCancelled) {
            viewsCancelled = true
            val cancel = MotionEvent.obtain(event)
            cancel.action = MotionEvent.ACTION_CANCEL
            dispatch(cancel)
            cancel.recycle()
        }
        if (phase == RustTouchListener.PHASE_MOVED) taken[id] = taker
    }

    /** Index of pointer [id] in [event]; its first pointer if it is gone. */
    private fun indexOf(event: MotionEvent, id: Int): Int = event.findPointerIndex(id).let { if (it < 0) 0 else it }

    private val loc = IntArray(2)

    /** Deliver pointer [index] of [event] (window coordinates) to [o] in
     *  its own coordinates, as its listener would have from `onTouch`. */
    private fun deliver(o: Observer, event: MotionEvent, index: Int, phase: Int): Int {
        val v = o.view
        val density = v.resources.displayMetrics.density.let { if (it > 0f) it else 1f }
        v.getLocationInWindow(loc)
        val x = (event.getX(index) - loc[0]) / density
        val y = (event.getY(index) - loc[1]) / density
        v.getLocationOnScreen(loc)
        val resp = o.listener.invoke(
            event.getPointerId(index).toLong(),
            phase,
            x,
            y,
            x + loc[0] / density,
            y + loc[1] / density,
            event.eventTime * 1_000_000L,
            event.getPressure(index),
        )
        if (resp and RustTouchListener.RESP_CLAIM != 0) v.parent?.requestDisallowInterceptTouchEvent(true)
        return resp
    }
}
