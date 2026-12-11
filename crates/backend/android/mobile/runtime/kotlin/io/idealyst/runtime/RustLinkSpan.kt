package io.idealyst.runtime

import android.text.TextPaint
import android.text.style.ClickableSpan
import android.view.View

/**
 * A link run of a styled text (`TextRun::link`): a [ClickableSpan] over the
 * run, carrying its target.
 *
 * [RustLabel] and [RustSelectableText] hit-test their spans themselves on a
 * touch (a label is not a `TextView`, and a selectable `TextView`'s movement
 * method never clicks a span) and activate the one the touch began and
 * ended on. Being a `ClickableSpan` is what makes the link reach
 * accessibility: the view reports its text, spans included, and TalkBack
 * lists each `ClickableSpan` in its links menu and activates it by calling
 * [onClick] on the view.
 *
 * The run's look is its own style spans, so this span draws nothing: no
 * theme link colour and no underline of its own.
 */
class RustLinkSpan(@JvmField val target: String) : ClickableSpan() {
    override fun onClick(widget: View) {
        (widget as? LinkActivator)?.activateLink(target)
    }

    override fun updateDrawState(ds: TextPaint) {}
}

/**
 * A styled text's link handler: a pointer to the Rust `LinkCallback`
 * (`TextOps::set_text_link_handler`), called with an activated run's target.
 */
class RustLinkListener(private val nativePtr: Long) {
    fun activate(target: String) = nativeActivate(nativePtr, target)

    private external fun nativeActivate(ptr: Long, target: String)
}
