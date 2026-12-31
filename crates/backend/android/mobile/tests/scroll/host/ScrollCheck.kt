// The runtime's scrollers on this machine: real `MotionEvent`s through
// Android's own dispatch into `ScrollView` and `HorizontalScrollView`, and
// their borders drawn to a bitmap, from the layoutlib that ships with Android
// Studio (run-host.sh).
//
// Not covered: the real `RecyclerView` (a stand-in here, RecyclerView.kt), a
// fling, and the hardware renderer. CHECKLIST.md has the steps for those.

package io.idealyst.runtime

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout

/** Run [f], letting the grid's reports to Rust fall flat: no library here. */
private fun withoutRust(f: () -> Unit) {
    try {
        f()
    } catch (_: UnsatisfiedLinkError) {
    }
}

/** Put [content] ([w] x [h]) in [scroller] and the scroller at ([x], [y]). */
private fun fill(scroller: ViewGroup, content: View, w: Int, h: Int, x: Int, y: Int, viewW: Int, viewH: Int) {
    if (scroller is RustVirtualGrid) {
        // Its `onLayout` reports to Rust; its box is all it needs here.
        scroller.left = x
        scroller.top = y
        scroller.right = x + viewW
        scroller.bottom = y + viewH
        scroller.setContentSize(w, h)
        scroller.addView(content)
        scroller.setCellFrame(content, 0, 0, w, h)
        return
    }
    scroller.addView(content)
    scroller.layout(x, y, x + viewW, y + viewH)
    content.layout(0, 0, w, h)
}

private const val OUTER_END = 3000

/** A 400 x 800 window filled by [outer], over content of [outerW] x
 *  [OUTER_END], with [inner] 200 x 200 at (100, 100) over 1000 x 1000. */
private class Nest(context: Context, val outer: ViewGroup, val inner: ViewGroup, outerW: Int = 3000, innerW: Int = 1000, innerH: Int = 1000) {
    val root = FrameLayout(context).apply { layout(0, 0, 400, 800) }

    init {
        val page = FrameLayout(context)
        page.addView(inner)
        root.addView(outer)
        fill(outer, page, outerW, OUTER_END, 0, 0, 400, 800)
        val content = FrameLayout(context)
        fill(inner, content, innerW, innerH, 100, 100, 200, 200)
    }

    private var time = 0L

    /** One drag of ([dx], [dy]) px from the middle of the inner scroller, a
     *  px at a time, lifted without a fling. */
    fun drag(dx: Int, dy: Int) {
        val steps = maxOf(Math.abs(dx), Math.abs(dy))
        val send = { action: Int, x: Float, y: Float ->
            withoutRust { root.dispatchTouchEvent(event(action, time, P(0, x, y))) }
            time += 10
        }
        send(MotionEvent.ACTION_DOWN, 200f, 200f)
        for (i in 1..steps) send(MotionEvent.ACTION_MOVE, 200f + dx * i / steps, 200f + dy * i / steps)
        send(MotionEvent.ACTION_CANCEL, 200f + dx, 200f + dy)
    }
}

private fun moved(v: View) = v.scrollX != 0 || v.scrollY != 0

/** #4336. The report's own case, both ways, to the edge and past it. */
private fun aVerticalScrollerInAPageTakesTheDrag(context: Context) {
    val n = Nest(context, RustScrollView(context), RustScrollView(context), outerW = 400, innerW = 200)
    n.drag(0, -60)
    expect("nested: a drag up scrolls the inner scroller", n.inner.scrollY > 40, true)
    expect("nested: and not the page", n.outer.scrollY, 0)
    val before = n.inner.scrollY
    n.drag(0, 30)
    expect("nested: a drag back down scrolls it back", n.inner.scrollY < before, true)

    // No edge stretch: it animates away on a device, and time stands still
    // here, so the next drag would only pull it back.
    n.inner.overScrollMode = View.OVER_SCROLL_NEVER
    n.inner.scrollTo(0, 780)
    n.drag(0, -100)
    expect("nested: a drag that reaches the edge stops there", n.inner.scrollY, 800)
    expect("nested: and stays off the page until it lifts", n.outer.scrollY, 0)
    n.drag(0, -60)
    expect("nested: the next drag moves the page", n.outer.scrollY > 40, true)
    val page = n.outer.scrollY
    n.drag(0, 30)
    expect("nested: away from its edge, the inner scroller moves again", n.inner.scrollY < 800, true)
    expect("nested: with the page left alone", n.outer.scrollY, page)
}

/** Content that fits has nothing to scroll: the page moves. */
private fun aScrollerWhoseContentFitsLeavesTheDragToThePage(context: Context) {
    val n = Nest(context, RustScrollView(context), RustScrollView(context), outerW = 400, innerW = 200, innerH = 200)
    n.drag(0, -60)
    expect("nested: the page scrolls from a scroller whose content fits", n.outer.scrollY > 40, true)
}

/** `overscroll_behavior: contain`: an inner scroller at its edge keeps the drag. */
private fun containKeepsTheDragAtTheEdge(context: Context) {
    val n = Nest(context, RustScrollView(context), RustScrollView(context), outerW = 400, innerW = 200)
    RustViewStyle.scrollSurface(n.inner, View.OVER_SCROLL_ALWAYS, true, true)
    n.inner.scrollTo(0, 800)
    n.drag(0, -60)
    expect("nested: contain keeps the page still", n.outer.scrollY, 0)
    RustViewStyle.scrollSurface(n.inner, View.OVER_SCROLL_ALWAYS, true, false)
    n.drag(0, -60)
    expect("nested: auto lets it move", n.outer.scrollY > 40, true)

    val fits = Nest(context, RustScrollView(context), RustScrollView(context), outerW = 400, innerW = 200, innerH = 200)
    RustViewStyle.scrollSurface(fits.inner, View.OVER_SCROLL_ALWAYS, true, true)
    fits.drag(0, -60)
    expect("nested: contain has no edge to hold when the content fits", fits.outer.scrollY > 40, true)
}

/** Offset [scroller]'s content by [px] on both axes, as a margin does. */
private fun inset(scroller: ViewGroup, px: Int) {
    val content = scroller.getChildAt(0)
    content.layout(px, px, px + content.width, px + content.height)
}

/** #4336. A bordered inner scroller whose content sat off its corner reported
 *  more to scroll at its end, so the page never got the drag. The same for one
 *  with padding of its own, which reported its end early. */
private fun aBorderedScrollerPassesTheDragOnAtItsEnd(context: Context) {
    for (horizontal in listOf(false, true)) for (padded in listOf(false, true)) {
        val make = { if (horizontal) RustHorizontalScrollView(context) else RustScrollView(context) }
        val n = Nest(context, make(), make(), outerW = if (horizontal) 3000 else 400, innerW = if (horizontal) 1000 else 200)
        n.inner.foreground = RustBorderDrawable().apply { update(2, Color.RED, 2, Color.RED, 2, Color.RED, 2, Color.RED) }
        n.inner.overScrollMode = View.OVER_SCROLL_NEVER
        if (padded) {
            n.inner.clipToPadding = false
            n.inner.setPadding(2, 2, 2, 2)
            n.inner.layout(100, 100, 300, 300)
        }
        inset(n.inner, 2)
        val offset = { if (horizontal) n.inner.scrollX else n.inner.scrollY }
        val page = { if (horizontal) n.outer.scrollX else n.outer.scrollY }
        val end = 800 + if (padded) 4 else 0
        val canScroll = { if (horizontal) n.inner.canScrollHorizontally(1) else n.inner.canScrollVertically(1) }
        val what = "nested: a ${if (padded) "padded " else ""}bordered ${if (horizontal) "horizontal" else "vertical"} scroller"

        n.inner.scrollTo(end - 2, end - 2)
        expect("$what short of its end can still scroll", canScroll(), true)
        n.drag(if (horizontal) -60 else 0, if (horizontal) 0 else -60)
        expect("$what drags to its end", offset(), end)
        expect("$what at its end cannot scroll further", canScroll(), false)
        n.drag(if (horizontal) -60 else 0, if (horizontal) 0 else -60)
        expect("$what at its end leaves the next drag to the page", page() > 40, true)
    }
}

/** A strip in a page: each takes the drags along its own axis. */
private fun crossedAxesDoNotCompete(context: Context) {
    val n = Nest(context, RustScrollView(context), RustHorizontalScrollView(context), outerW = 400, innerH = 200)
    n.drag(-60, 0)
    expect("nested: a sideways drag scrolls the strip", n.inner.scrollX > 40, true)
    expect("nested: a sideways drag leaves the page", n.outer.scrollY, 0)
    n.drag(0, -60)
    expect("nested: a drag up over the strip scrolls the page", n.outer.scrollY > 40, true)
}

/** The rule is one for every scroller the backend builds, as either side. */
private fun everyPairSettlesTheSameWay(context: Context) {
    class Kind(val name: String, val x: Boolean, val y: Boolean, val make: () -> ViewGroup)
    val kinds = listOf(
        Kind("vertical", false, true) { RustScrollView(context) },
        Kind("horizontal", true, false) { RustHorizontalScrollView(context) },
        Kind("two-axis", true, true) { RustTwoAxisScrollView(context) },
        Kind("list", false, true) { RustRecyclerView(context) },
        Kind("grid", true, true) { RustVirtualGrid(context, 0) },
    )
    for (outer in kinds) for (inner in kinds) {
        for ((dx, dy) in listOf(-60 to 0, 0 to -60)) {
            val axis = if (dx != 0) "sideways" else "up"
            val inAxis = if (dx != 0) inner.x else inner.y
            val outAxis = if (dx != 0) outer.x else outer.y
            val what = "nested: a drag $axis on a ${inner.name} scroller in a ${outer.name} one"
            val n = Nest(context, outer.make(), inner.make())
            n.drag(dx, dy)
            expect("$what moves the inner", moved(n.inner), inAxis)
            expect("$what moves the outer", moved(n.outer), outAxis && !inAxis)
            if (!inAxis) continue
            val edge = Nest(context, outer.make(), inner.make())
            withoutRust { edge.inner.scrollTo(780, 780) }
            edge.drag(dx * 2, dy * 2)
            expect("$what, past the inner's edge, moves the outer", moved(edge.outer), false)
        }
    }
}

/** Three deep: the innermost that can move takes the drag, then the next. */
private fun theInnermostThatCanMoveWins(context: Context) {
    val middle = RustScrollView(context)
    val n = Nest(context, RustScrollView(context), middle, outerW = 400, innerW = 200)
    val innermost = RustScrollView(context)
    (middle.getChildAt(0) as ViewGroup).addView(innermost)
    fill(innermost, FrameLayout(context), 200, 400, 0, 0, 200, 200)
    n.drag(0, -60)
    expect("nested: the innermost first", listOf(moved(innermost), moved(middle), moved(n.outer)), listOf(true, false, false))
    innermost.scrollTo(0, 200)
    n.drag(0, -60)
    expect("nested: then the one around it", listOf(moved(middle), moved(n.outer)), listOf(true, false))
}

/** Only a scroller the touch goes through counts: not one under an overlay. */
private fun aCoveredScrollerDoesNotHoldTheDrag(context: Context) {
    val n = Nest(context, RustScrollView(context), RustScrollView(context), outerW = 400, innerW = 200)
    val cover = FrameLayout(context).apply { isClickable = true }
    (n.outer.getChildAt(0) as ViewGroup).addView(cover)
    cover.layout(100, 100, 300, 300)
    n.drag(0, -60)
    expect("nested: a drag on what covers a scroller moves the page", n.outer.scrollY > 40 && !moved(n.inner), true)
}

/** #4337. The border is on the scroller's box at every scroll offset. */
private fun theBorderStaysOnTheFrame(context: Context) {
    val scrollers = listOf(
        "horizontal" to RustHorizontalScrollView(context),
        "vertical" to RustScrollView(context),
        "two-axis" to RustTwoAxisScrollView(context),
        "grid" to RustVirtualGrid(context, 0),
    )
    for ((name, scroller) in scrollers) for (uniform in listOf(true, false)) {
        (scroller.parent as? ViewGroup)?.removeView(scroller)
        scroller.removeAllViews()
        val root = FrameLayout(context).apply { layout(0, 0, 400, 400) }
        root.addView(scroller)
        fill(scroller, FrameLayout(context), 600, 600, 50, 50, 200, 200)
        // One colour is a single stroke; two are drawn side by side.
        val side = if (uniform) Color.RED else Color.BLUE
        scroller.foreground = RustBorderDrawable().apply { update(4, Color.RED, 4, side, 4, Color.RED, 4, side) }
        val still = draw(root)
        val what = "border: a $name scroller's${if (uniform) "" else " two-colour"} border"
        expect("$what is on its left edge", still.getPixel(52, 150), side)
        withoutRust { scroller.scrollTo(92, 92) }
        expect("$what has scrolled content under it", moved(scroller), true)
        val scrolled = draw(root)
        var differing = 0
        for (x in 0 until 400) for (y in 0 until 400) if (still.getPixel(x, y) != scrolled.getPixel(x, y)) differing++
        expect("$what does not move with the content (pixels changed)", differing, 0)
        withoutRust { scroller.scrollTo(0, 0) }
    }
}

/** What [root] draws, without the scrollbars, which do move. */
private fun draw(root: ViewGroup): Bitmap {
    root.getChildAt(0).apply {
        isHorizontalScrollBarEnabled = false
        isVerticalScrollBarEnabled = false
    }
    val bitmap = Bitmap.createBitmap(400, 400, Bitmap.Config.ARGB_8888)
    root.draw(Canvas(bitmap))
    return bitmap
}

fun main(args: Array<String>) {
    val context = startLayoutlib(args[0])
    aVerticalScrollerInAPageTakesTheDrag(context)
    aScrollerWhoseContentFitsLeavesTheDragToThePage(context)
    containKeepsTheDragAtTheEdge(context)
    aBorderedScrollerPassesTheDragOnAtItsEnd(context)
    crossedAxesDoNotCompete(context)
    everyPairSettlesTheSameWay(context)
    theInnermostThatCanMoveWins(context)
    aCoveredScrollerDoesNotHoldTheDrag(context)
    theBorderStaysOnTheFrame(context)
    finish("scroll")
}
