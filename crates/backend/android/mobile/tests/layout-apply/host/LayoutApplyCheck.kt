// Runs RustLayoutApply.applyFrames on this machine over Android's own views
// and LayoutParams, from the layoutlib that ships with Android Studio
// (run-host.sh): which frames it writes and which views it asks to lay out
// again.
//
// Not covered: the Rust half of the layout pass (which views and frames it
// hands over, JNI) and Android's measure and layout that a request starts,
// which needs a window.

package io.idealyst.runtime

import android.content.Context
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.drawerlayout.widget.DrawerLayout

/** A view that counts the layout requests made of it. */
private class Counting(context: Context) : View(context) {
    var requests = 0

    override fun requestLayout() {
        requests++
        super.requestLayout()
    }
}

/** [view]'s requests while [frame] is applied to it. */
private fun requestsApplying(view: Counting, vararg frame: Int): Int {
    view.requests = 0
    RustLayoutApply.applyFrames(arrayOf(view), frame)
    return view.requests
}

private fun placed(view: View): List<Int> {
    val lp = view.layoutParams as ViewGroup.MarginLayoutParams
    return listOf(lp.leftMargin, lp.topMargin, lp.width, lp.height, lp.rightMargin, lp.bottomMargin)
}

fun main(args: Array<String>) {
    val context = startLayoutlib(args[0])
    val parent = FrameLayout(context)
    val view = Counting(context)
    parent.addView(view)

    expect("first: requests layout", requestsApplying(view, 10, 20, 100, 50) > 0, true)
    expect("first: placed", placed(view), listOf(10, 20, 100, 50, 0, 0))

    // Every pass wrote every view's frame, and `setLayoutParams` asks the
    // view to lay out again whether or not anything changed.
    expect("unchanged: requests layout", requestsApplying(view, 10, 20, 100, 50), 0)
    expect("unchanged: placed", placed(view), listOf(10, 20, 100, 50, 0, 0))

    expect("moved: requests layout", requestsApplying(view, 10, 30, 100, 50) > 0, true)
    expect("moved: placed", placed(view), listOf(10, 30, 100, 50, 0, 0))

    expect("resized: requests layout", requestsApplying(view, 10, 30, 120, 50) > 0, true)
    expect("resized: placed", placed(view), listOf(10, 30, 120, 50, 0, 0))

    // A style's size hint (MATCH_PARENT for a percent width) written since:
    // the same frame from the pass puts its width back.
    view.layoutParams = (view.layoutParams as ViewGroup.MarginLayoutParams).apply { width = ViewGroup.LayoutParams.MATCH_PARENT }
    expect("rewritten: requests layout", requestsApplying(view, 10, 30, 120, 50) > 0, true)
    expect("rewritten: placed", placed(view), listOf(10, 30, 120, 50, 0, 0))

    view.layoutParams = (view.layoutParams as ViewGroup.MarginLayoutParams).apply { rightMargin = 4 }
    expect("trailing margin: requests layout", requestsApplying(view, 10, 30, 120, 50) > 0, true)
    expect("trailing margin: placed", placed(view), listOf(10, 30, 120, 50, 0, 0))

    // Params that hold no margins are replaced by ones that do.
    val plain = Counting(context)
    plain.layoutParams = ViewGroup.LayoutParams(120, 50)
    expect("wrapped: requests layout", requestsApplying(plain, 10, 30, 120, 50) > 0, true)
    expect("wrapped: placed", placed(plain), listOf(10, 30, 120, 50, 0, 0))

    // A drawer's panel keeps the params its DrawerLayout gave it.
    val drawer = DrawerLayout(context)
    val panel = Counting(context)
    drawer.addView(panel, ViewGroup.MarginLayoutParams(240, ViewGroup.LayoutParams.MATCH_PARENT))
    expect("drawer panel: requests layout", requestsApplying(panel, 0, 0, 400, 800), 0)
    expect("drawer panel: width", panel.layoutParams.width, 240)

    finish("layout-apply")
}
