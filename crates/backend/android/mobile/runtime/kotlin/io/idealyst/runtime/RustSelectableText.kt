package io.idealyst.runtime

import android.content.Context
import android.text.Spanned
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.ViewConfiguration
import android.widget.TextView
import kotlin.math.abs

/**
 * A selectable `text` (`text(selectable = true)`): a `TextView` with
 * `setTextIsSelectable(true)` (see [RustViewFactory.selectableText]) whose
 * link runs ([RustLinkSpan]) open on a tap, as a label's do.
 *
 * Every touch still goes to `TextView`, so a long press selects and the
 * handles and copy menu work as before. A selectable `TextView` uses
 * `ArrowKeyMovementMethod`, which never clicks a `ClickableSpan`, and
 * `LinkMovementMethod` would take selection away; so the view watches the
 * touch itself and activates the link the touch began and ended on when it
 * was a tap: released within the long-press timeout, not moved past the
 * touch slop, and with no selection left behind.
 *
 * TalkBack reaches the links through `TextView`'s own `ClickableSpan`
 * support, which calls [RustLinkSpan.onClick] with this view.
 */
class RustSelectableText(context: Context) : TextView(context), LinkActivator {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)

    /** Where link activations go; `null` for a text without links. */
    private var linkListener: RustLinkListener? = null

    /** The link run a touch went down on, and where, until it ends. */
    private var pressedLink: RustLinkSpan? = null
    private var downX = 0f
    private var downY = 0f

    override fun setLinkListener(listener: RustLinkListener) {
        linkListener = listener
    }

    override fun hasLinkAt(x: Float, y: Float): Boolean = linkAt(x, y) != null

    override fun activateLink(target: String) {
        linkListener?.activate(target)
    }

    /**
     * The link run whose glyph is under ([x], [y]) (view coordinates), or
     * `null`. Only a glyph counts, not the space past a line's end.
     */
    private fun linkAt(x: Float, y: Float): RustLinkSpan? {
        val spanned = text as? Spanned ?: return null
        val l = layout ?: return null
        val lx = x - totalPaddingLeft + scrollX
        val ly = y - totalPaddingTop + scrollY
        if (ly < 0 || ly >= l.height) return null
        val line = l.getLineForVertical(ly.toInt())
        if (lx < l.getLineLeft(line) || lx >= l.getLineRight(line)) return null
        var at = l.getOffsetForHorizontal(line, lx)
        if (at > l.getLineStart(line) && l.getPrimaryHorizontal(at) > lx) at -= 1
        return spanned.getSpans(at, at + 1, RustLinkSpan::class.java).firstOrNull {
            spanned.getSpanStart(it) <= at && at < spanned.getSpanEnd(it)
        }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val handled = super.onTouchEvent(event)
        if (linkListener == null) return handled
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                pressedLink = linkAt(event.x, event.y)
                downX = event.x
                downY = event.y
            }
            MotionEvent.ACTION_MOVE -> {
                val slop = ViewConfiguration.get(context).scaledTouchSlop
                if (abs(event.x - downX) > slop || abs(event.y - downY) > slop) pressedLink = null
            }
            MotionEvent.ACTION_UP -> {
                val pressed = pressedLink
                pressedLink = null
                val tap = event.eventTime - event.downTime < ViewConfiguration.getLongPressTimeout()
                if (pressed != null && tap && !hasSelection() && linkAt(event.x, event.y) === pressed) {
                    activateLink(pressed.target)
                }
            }
            MotionEvent.ACTION_CANCEL -> pressedLink = null
        }
        // A link takes the whole gesture, so its UP reaches this view.
        return handled || pressedLink != null
    }

    override fun onResolvePointerIcon(event: MotionEvent, pointerIndex: Int): PointerIcon? {
        if (linkListener != null && linkAt(event.getX(pointerIndex), event.getY(pointerIndex)) != null) {
            return PointerIcon.getSystemIcon(context, PointerIcon.TYPE_HAND)
        }
        return super.onResolvePointerIcon(event, pointerIndex)
    }
}

/**
 * A text whose link runs open: [RustLabel] and [RustSelectableText]. The
 * backend gives it a listener (`TextOps::set_text_link_handler`), and a tap
 * or TalkBack activates a link through it.
 */
interface LinkActivator {
    fun setLinkListener(listener: RustLinkListener)
    fun activateLink(target: String)

    /** Whether a link run's glyph is under ([x], [y]) (view coordinates). */
    fun hasLinkAt(x: Float, y: Float): Boolean
}
