package io.idealyst.runtime

import android.content.Context
import android.graphics.Canvas
import android.graphics.drawable.Drawable
import android.view.MotionEvent
import android.view.View
import android.widget.Button

/**
 * The `button` primitive: a platform `Button` that also draws a leading and
 * a trailing icon.
 *
 * A `TextView`'s compound drawables sit at the view's edges, so a button
 * wider than its content would pull the icons away from the label. Web lays
 * the three out as one centred row (leading, label, trailing, each icon 1em
 * of the label's font with a 0.4em gap), so the icons' room is added to the
 * compound padding, which `TextView` measures with and centres the label
 * between, and [onDraw] places the icons against the label's drawn lines.
 *
 * The icons take the colour the label is drawn in ([currentTextColor], which
 * follows the enabled and pressed states). The label stays the view's whole
 * text, so accessibility reads it alone.
 */
class RustIconButton(context: Context) : Button(context) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)

    // Nullable and unset until [setIcons]: `TextView`'s constructor already
    // asks for the compound padding, before any initialiser here has run.
    private var leading: Drawable? = null
    private var trailing: Drawable? = null

    /** Set or swap the icons; `null` removes one. */
    fun setIcons(leading: Drawable?, trailing: Drawable?) {
        this.leading = leading?.mutate()
        this.trailing = trailing?.mutate()
        requestLayout()
        invalidate()
    }

    private fun room(icon: Drawable?): Int =
        if (icon == null) 0 else Math.round(textSize * (1f + GAP_EM))

    private val rtl: Boolean
        get() = layoutDirection == View.LAYOUT_DIRECTION_RTL

    override fun getCompoundPaddingLeft(): Int =
        super.getCompoundPaddingLeft() + room(if (rtl) trailing else leading)

    override fun getCompoundPaddingRight(): Int =
        super.getCompoundPaddingRight() + room(if (rtl) leading else trailing)

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val left = (if (rtl) trailing else leading)
        val right = (if (rtl) leading else trailing)
        if (left == null && right == null) return
        val lines = layout ?: return
        if (lines.lineCount == 0) return
        var start = Float.MAX_VALUE
        var end = -Float.MAX_VALUE
        for (i in 0 until lines.lineCount) {
            start = minOf(start, lines.getLineLeft(i))
            end = maxOf(end, lines.getLineRight(i))
        }
        val origin = compoundPaddingLeft.toFloat()
        val em = Math.round(textSize)
        val gap = textSize * GAP_EM
        val top = scrollY + (height - em) / 2
        left?.let { draw(canvas, it, Math.round(origin + start - gap) - em, top, em) }
        right?.let { draw(canvas, it, Math.round(origin + end + gap), top, em) }
    }

    private fun draw(canvas: Canvas, icon: Drawable, x: Int, y: Int, size: Int) {
        icon.setTint(currentTextColor)
        icon.setBounds(x, y, x + size, y + size)
        icon.draw(canvas)
    }

    private companion object {
        /** The row's gap, in ems of the label's font. */
        const val GAP_EM = 0.4f
    }
}
