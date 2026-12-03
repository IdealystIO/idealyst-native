package io.idealyst.runtime

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.text.style.ReplacementSpan

/**
 * A chip drawn in place of the one character it spans: the `rich-text`
 * SDK's inline object. The editor's text holds a U+FFFC for each object
 * and this span covers it, so the `EditText` treats the chip as one
 * character (the caret steps over it, Delete removes it) while drawing a
 * rounded label of any width.
 *
 * @param label what the chip reads.
 * @param background ARGB fill, or 0 for none.
 * @param foreground ARGB label colour, or 0 to use the text's.
 * @param paddingX horizontal padding, px.
 * @param radius corner radius, px.
 */
class RustChipSpan(
    private val label: String,
    private val background: Int,
    private val foreground: Int,
    private val paddingX: Float,
    private val radius: Float,
) : ReplacementSpan() {
    override fun getSize(paint: Paint, text: CharSequence?, start: Int, end: Int, fm: Paint.FontMetricsInt?): Int {
        if (fm != null) paint.getFontMetricsInt(fm)
        return (paint.measureText(label) + 2 * paddingX).toInt() + 1
    }

    override fun draw(
        canvas: Canvas, text: CharSequence?, start: Int, end: Int,
        x: Float, top: Int, y: Int, bottom: Int, paint: Paint,
    ) {
        val width = paint.measureText(label) + 2 * paddingX
        val fm = paint.fontMetrics
        if (background != 0) {
            val fill = Paint(paint)
            fill.color = background
            fill.style = Paint.Style.FILL
            canvas.drawRoundRect(RectF(x, y + fm.ascent, x + width, y + fm.descent), radius, radius, fill)
        }
        val ink = Paint(paint)
        if (foreground != 0) ink.color = foreground
        canvas.drawText(label, x + paddingX, y.toFloat(), ink)
    }
}
