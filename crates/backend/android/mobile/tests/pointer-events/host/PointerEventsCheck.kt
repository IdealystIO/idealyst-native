// `pointer_events` over Android's own `ViewGroup` / `View` dispatch, from the
// layoutlib that ships with Android Studio (run-host.sh), with the runtime's
// real view classes. #4355: a closed idea-ui-nav Drawer keeps a full-window
// clickable scrim mounted with `pointer_events: none`, which took every tap.
//
// Not covered: the style reaching `setPointerEvents` (JNI).

package io.idealyst.runtime

import android.content.Context
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup

/** A content control that counts the gestures it was handed. */
private class Control(context: Context) : View(context) {
    var downs = 0
    var hovers = 0

    init {
        isClickable = true
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) downs++
        return true
    }
}

/** A clickable view of a runtime class, counting what reaches its listener. */
private class Clicks(view: View) {
    var count = 0

    init {
        view.isClickable = true
        // A touch listener, as `on_touch` and the style states use: it hears
        // every down the view is handed.
        view.setOnTouchListener { _, e ->
            if (e.actionMasked == MotionEvent.ACTION_DOWN) count++
            true
        }
    }
}

private fun <T : View> ViewGroup.place(child: T, left: Int, top: Int, width: Int, height: Int): T {
    addView(child)
    child.layout(left, top, left + width, top + height)
    return child
}

private class Window(val context: Context) {
    val root = RustFrameLayout(context).apply { layout(0, 0, 400, 800) }

    /** The app's content: one control over the whole window. */
    val content = root.place(Control(context), 0, 0, 400, 800)

    private var time = 0L

    fun tap(x: Float, y: Float) {
        for (action in intArrayOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_CANCEL)) {
            root.dispatchTouchEvent(event(action, time++, P(0, x, y)))
        }
    }
}

private fun set(view: View, code: Int) = RustPointerEvents.setPointerEvents(view, code)

private const val NONE = RustPointerEvents.NONE
private const val AUTO = RustPointerEvents.AUTO

/** The Drawer's scrim: a pressable over the content, `none` while closed and
 *  `auto` while open. */
private fun aClosedDrawerScrimLetsTheTapThrough(context: Context) {
    val w = Window(context)
    val scrim = w.root.place(RustPressDownLayout(context), 0, 0, 400, 800)
    val pressed = Clicks(scrim)
    set(scrim, NONE)
    w.tap(100f, 100f)
    expect("closed: the content takes the tap", w.content.downs, 1)
    expect("closed: the scrim doesn't", pressed.count, 0)

    set(scrim, AUTO)
    w.tap(100f, 100f)
    expect("open: the scrim takes the press", pressed.count to w.content.downs, 1 to 1)

    set(scrim, 0)
    set(w.root, 0)
    val unset = Window(context)
    val over = Clicks(unset.root.place(RustFrameLayout(context), 0, 0, 400, 800))
    unset.tap(100f, 100f)
    expect("unset: the view on top takes it", over.count to unset.content.downs, 1 to 0)
}

/** A click-through overlay: a `none` portal container, a `none` strip in it
 *  and a card that opts back in, with a button inside. */
private fun anAutoChildOfANoneParentStillTakesTheTouch(context: Context) {
    val w = Window(context)
    val overlay = w.root.place(RustFrameLayout(context), 0, 0, 400, 800)
    set(overlay, NONE)
    val strip = overlay.place(RustFrameLayout(context), 0, 600, 400, 200)
    val card = strip.place(RustFrameLayout(context), 100, 50, 200, 100)
    set(card, AUTO)
    val button = Clicks(card.place(RustFrameLayout(context), 10, 10, 60, 40))

    w.tap(130f, 670f)
    expect("on the card's button", button.count to w.content.downs, 1 to 0)
    w.tap(20f, 620f)
    expect("on the strip beside the card", button.count to w.content.downs, 1 to 1)
    w.tap(200f, 100f)
    expect("on the empty overlay", w.content.downs, 2)

    // A `none` below the `auto` turns its own subtree off again.
    set(card.getChildAt(0), NONE)
    val onCard = Clicks(card)
    w.tap(130f, 670f)
    expect("a nested none declines to its auto parent", button.count to onCard.count, 1 to 1)
}

/** Unset views under a `none` one inherit it, stock widgets included. */
private fun aNoneSubtreeIsTransparent(context: Context) {
    val w = Window(context)
    val panel = w.root.place(RustFrameLayout(context), 0, 0, 400, 800)
    set(panel, NONE)
    val child = Clicks(panel.place(RustFrameLayout(context), 0, 0, 200, 200))
    val toggle = panel.place(RustSwitch(context), 0, 300, 200, 100)
    var toggles = 0
    toggle.setOnTouchListener { _, _ ->
        toggles++
        true
    }
    w.tap(50f, 50f)
    w.tap(50f, 350f)
    expect("nothing in the panel takes a tap", child.count to toggles, 0 to 0)
    expect("the content does", w.content.downs, 2)
}

/** A `none` scroller over the content neither scrolls nor takes the press. */
private fun aNoneScrollerIsTransparent(context: Context) {
    val w = Window(context)
    val scroller = w.root.place(RustScrollView(context), 0, 0, 400, 800)
    set(scroller, NONE)
    w.tap(100f, 100f)
    expect("through the scroller", w.content.downs, 1)
}

/** Mouse hover follows the same verdict. */
private fun hoverGoesThroughToo(context: Context) {
    val over = RustFrameLayout(context).apply { layout(0, 0, 400, 800) }
    over.isClickable = true
    val hover = event(MotionEvent.ACTION_HOVER_ENTER, 0, P(0, 10f, 10f))
    set(over, NONE)
    expect("a none view declines hover", RustPointerEvents.takesGeneric(over, hover), false)
    val exit = event(MotionEvent.ACTION_HOVER_EXIT, 1, P(0, 10f, 10f))
    expect("but hears the exit", RustPointerEvents.takesGeneric(over, exit), true)
    set(over, AUTO)
    expect("an auto view takes hover", RustPointerEvents.takesGeneric(over, hover), true)
}

fun main(args: Array<String>) {
    val context = startLayoutlib(args[0])
    aClosedDrawerScrimLetsTheTapThrough(context)
    anAutoChildOfANoneParentStillTakesTheTouch(context)
    aNoneSubtreeIsTransparent(context)
    aNoneScrollerIsTransparent(context)
    hoverGoesThroughToo(context)
    finish("pointer-events")
}
