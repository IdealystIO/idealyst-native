package io.idealyst.runtime

import android.graphics.Typeface
import android.text.TextPaint
import android.text.style.MetricAffectingSpan

/**
 * One styled stretch of the `rich-text` SDK's Markdown mode: everything a
 * run of text can be (bold, italic, a heading's size, monospace code,
 * strikethrough, a link, quiet markup, a tint behind code) in one span, so
 * the editor can take back exactly the spans it drew on each redraw and
 * leave the keyboard's own (the composing underline) alone.
 *
 * @param flags [BOLD], [ITALIC], [STRIKE], [LINK], [MONO], OR-ed.
 * @param scale text size over the editor's, 1 for none.
 * @param alpha opacity over the text's, 1 for none.
 * @param background ARGB tint behind the text, or 0 for none.
 */
class RustStyleSpan(
    private val flags: Int,
    private val scale: Float,
    private val alpha: Float,
    private val background: Int,
) : MetricAffectingSpan() {
    companion object {
        const val BOLD = 1
        const val ITALIC = 2
        const val STRIKE = 4
        const val LINK = 8
        const val MONO = 16
    }

    override fun updateMeasureState(paint: TextPaint) = applyMetrics(paint)

    override fun updateDrawState(paint: TextPaint) {
        applyMetrics(paint)
        if (flags and LINK != 0) {
            paint.color = paint.linkColor
            paint.isUnderlineText = true
        }
        if (flags and STRIKE != 0) paint.isStrikeThruText = true
        if (alpha < 1f) paint.alpha = (paint.alpha * alpha).toInt()
        if (background != 0) paint.bgColor = background
    }

    private fun applyMetrics(paint: TextPaint) {
        if (scale != 1f) paint.textSize = paint.textSize * scale
        val base = if (flags and MONO != 0) Typeface.MONOSPACE else (paint.typeface ?: Typeface.DEFAULT)
        var style = 0
        if (flags and BOLD != 0) style = style or Typeface.BOLD
        if (flags and ITALIC != 0) style = style or Typeface.ITALIC
        paint.typeface = if (style != 0) Typeface.create(base, style) else base
    }
}
