package io.idealyst.runtime

import android.content.Context
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.TextView

/**
 * The backend's most-created views, built and configured in one JNI call:
 * a mounted list creates a view and a label per cell.
 */
object RustViewFactory {
    /**
     * The size, in dp, of text whose style sets none: a `TextView`'s own
     * 14sp default, in dp. Not sp: the framework follows the OS text size
     * itself (`runtime_shared::text_scale`), under the app's clamp, by
     * restyling such text at the scaled size. A default in sp would be
     * scaled once more by Android, and an app that turned the setting off
     * (`TextScaling::fixed()`) would still see it. Mirrors the backend's
     * `StyleOps::unstyled_font_size`.
     */
    const val UNSTYLED_TEXT_DP = 14f

    /** [UNSTYLED_TEXT_DP] for a `text_input` / `text_area` ([RustEditText]):
     *  an `EditText`'s 18sp default, in dp. Mirrors the backend's
     *  `StyleOps::unstyled_input_font_size`. */
    const val UNSTYLED_INPUT_DP = 18f

    /** A `view`: a [RustView], the `FrameLayout` the layout pass positions
     *  by its margins (and that can take focus, keys and text when asked).
     *  Its children draw past its edges unless it states `overflow: hidden`
     *  ([RustViewStyle.unclipped]), as on iOS and web. */
    @JvmStatic
    fun view(context: Context): FrameLayout {
        val v = RustView(context)
        RustViewStyle.unclipped(v)
        v.layoutParams = defaultLayoutParams()
        return v
    }

    /** A `text`: a [RustLabel] holding `content`. Its defaults are the
     *  backend's TextView setup: see [RustLabel]. */
    @JvmStatic
    fun text(context: Context, content: String): RustLabel {
        val v = RustLabel(context)
        v.setText(content)
        v.layoutParams = defaultLayoutParams()
        return v
    }

    /**
     * A selectable `text` (`text(selectable = true)`): Android's own
     * selectable text, a `TextView` ([RustSelectableText], whose link runs
     * open on a tap) with `setTextIsSelectable(true)` —
     * long-press, handles, the copy menu — which a self-drawing
     * [RustLabel] cannot offer. Set up to render as a label does: no font
     * padding, line spacing 1.0, no minimum height, drawn from the top at
     * the start, zero padding, and the View default importance for
     * accessibility (the constructor raises it).
     */
    @JvmStatic
    fun selectableText(context: Context, content: String): TextView {
        val v = RustSelectableText(context)
        v.includeFontPadding = false
        v.setLineSpacing(0f, 1f)
        v.minHeight = 0
        v.minimumHeight = 0
        v.gravity = Gravity.TOP or Gravity.START
        v.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
        v.setPadding(0, 0, 0, 0)
        v.setTextIsSelectable(true)
        v.setTextSize(android.util.TypedValue.COMPLEX_UNIT_DIP, UNSTYLED_TEXT_DP)
        v.text = content
        v.layoutParams = defaultLayoutParams()
        return v
    }

    /**
     * `MarginLayoutParams`, not the bare `ViewGroup.LayoutParams`: a
     * margin-aware parent (`ScrollView.measureChildWithMargins`) casts its
     * child's params and throws `ClassCastException` otherwise.
     */
    private fun defaultLayoutParams() =
        ViewGroup.MarginLayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
        )
}
