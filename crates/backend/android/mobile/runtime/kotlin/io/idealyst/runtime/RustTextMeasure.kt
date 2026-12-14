package io.idealyst.runtime

import android.text.Layout
import android.text.TextPaint
import android.view.View
import android.widget.TextView
import kotlin.math.ceil

/**
 * Text sizing that `View.measure` cannot answer by itself.
 */
object RustTextMeasure {
    /**
     * The text's CSS min-content width in px: its widest unbreakable run
     * (a word, split on whitespace) plus the view's horizontal padding.
     *
     * The layout's min-content probe used to measure at `AT_MOST 0`, where
     * `TextView` breaks inside words and wraps one character a line — a
     * tall column of single glyphs whose height can leak into a parent's
     * size. Web min-content wraps between words, and this is that width.
     * Each run is measured with `Layout.getDesiredWidth` over the view's
     * own text, so spans (a bold run, a larger run) count.
     *
     * Returns 0 for a single-line view (`maxLines == 1`): it truncates
     * rather than wraps, so its narrowest is the ellipsis, which the
     * `AT_MOST 0` probe already gives.
     */
    @JvmStatic
    fun minContentWidth(view: RustLabel): Int =
        widestWord(view.getText(), view.paint, view.getMaxLines(), view.paddingLeft + view.paddingRight)

    /** [minContentWidth] for a selectable `text`, a `TextView`. */
    @JvmStatic
    fun minContentWidth(view: TextView): Int =
        widestWord(view.text ?: "", view.paint, view.maxLines, view.compoundPaddingLeft + view.compoundPaddingRight)

    /**
     * The font metrics of [view]'s font, as the label lays text out
     * (`TextOps::font_metrics`), in dp: `[advance, lineHeight, ascent,
     * descent, monospace (1 or 0)]`.
     *
     * The backend gives a fresh label the family, weight, style and size
     * a `text` with that font gets; this measures it. `advance` is the
     * paint's width of one `M` (averaged over 100, as a run of `M`s lays
     * out); `lineHeight` is the height [RustLabel.measureSize] gives one
     * unwrapped line, so it is exactly a one-line `text`'s height. The
     * face counts as fixed-pitch when `i` and `M` advance the same.
     * The label's text is left as it was.
     */
    @JvmStatic
    fun fontMetrics(view: RustLabel): FloatArray {
        val density = view.resources.displayMetrics.density
        val paint = view.paint
        val before = view.getText()
        val unspecified = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
        view.setText("M")
        val line = view.measureSize(unspecified, unspecified).toInt()
        view.setText(before)
        val advance = paint.measureText(HUNDRED_M) / 100f
        val mono = kotlin.math.abs(paint.measureText("i") - paint.measureText("M")) < 0.01f
        val fm = paint.fontMetrics
        return floatArrayOf(
            advance / density,
            line / density,
            -fm.ascent / density,
            fm.descent / density,
            if (mono) 1f else 0f,
        )
    }

    private val HUNDRED_M = "M".repeat(100)

    private fun widestWord(text: CharSequence, paint: TextPaint, maxLines: Int, padding: Int): Int {
        if (maxLines == 1) return 0
        var widest = 0f
        var start = -1
        for (i in 0..text.length) {
            val boundary = i == text.length || text[i].isWhitespace()
            if (boundary) {
                if (start >= 0) {
                    widest = maxOf(widest, Layout.getDesiredWidth(text, start, i, paint))
                    start = -1
                }
            } else if (start < 0) {
                start = i
            }
        }
        return ceil(widest).toInt() + padding
    }
}
