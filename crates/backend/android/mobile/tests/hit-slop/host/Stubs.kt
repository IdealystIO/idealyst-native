// Stand-ins for the three classes RustHitSlop.kt names besides Android's own,
// so the check compiles that one file and not the whole runtime with its
// AndroidX closure.

package io.idealyst.runtime

import android.content.Context
import android.view.View
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ScrollView

object RustViewStyle {
    fun clipsByDefault(view: View) = view is ScrollView || view is HorizontalScrollView
}

class RustView(context: Context) : FrameLayout(context) {
    fun isFocusTarget() = false
}
