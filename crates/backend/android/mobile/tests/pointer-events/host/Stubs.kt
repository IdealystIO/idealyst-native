// Stand-ins for what the compiled runtime files name besides Android's own, so
// the check doesn't compile the whole runtime with its AndroidX closure.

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
