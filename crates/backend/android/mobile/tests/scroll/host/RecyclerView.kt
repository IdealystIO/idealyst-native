// A stand-in for androidx's RecyclerView, whose own closure is not on the
// check's classpath: a vertical list that claims a drag at the slop, as the
// real one does. It checks what RustRecyclerView adds, not RecyclerView.

package androidx.recyclerview.widget

import android.content.Context
import android.view.MotionEvent
import android.widget.ScrollView

open class RecyclerView(context: Context) : ScrollView(context) {
    class LayoutManager {
        fun canScrollHorizontally() = false
        fun canScrollVertically() = true
    }

    val layoutManager: LayoutManager? = LayoutManager()

    override fun onInterceptTouchEvent(ev: MotionEvent): Boolean = super.onInterceptTouchEvent(ev)
}
