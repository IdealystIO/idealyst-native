package io.idealyst.runtime

import android.content.Context
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout

/**
 * The full-bleed overlay `View` a modal portal with an `on_dismiss` renders
 * into (`imp/primitives/overlay.rs`). Back (button, or the gesture's
 * synthesized `KEYCODE_BACK`) and Escape close it, as an `android.app.Dialog`
 * closes on cancel and as every other backend closes an overlay with an
 * `on_dismiss`. A portal that also has an `on_back` gets Back there instead,
 * so one with steps of its own goes back one. A stack navigator inside the
 * overlay with somewhere to go back to takes Back ahead of both
 * ([RustStackPresenter.backWithin]).
 *
 * An overlay opened over this one (a menu, a popover) goes first. It doesn't
 * trap focus, so the key still arrives here: Back asks the stacks in the
 * topmost overlay and leaves this one's alone, and Rust passes the callback
 * on to the portal above (`escape_dismiss::act_above`). One that does hold
 * focus (a field in a popover) handles the key itself, as an overlay over a
 * modal does even without trapping ([overModal]).
 *
 * The handling is in [dispatchKeyEvent], after the children: the key first
 * goes down the focus path, so a focused field inside the modal gets it, and
 * only a key nothing below consumed dismisses. That covers both the overlay
 * itself holding focus (it takes focus when revealed) and a field inside it
 * holding focus — a `View.OnKeyListener` on the overlay would run only in the
 * first case. A field passes an unclaimed Escape on to here: it is a
 * [RustEditText], which declines the API 37+ `TextView` default of taking
 * Escape to blur itself.
 *
 * Ordering with the rest of Back handling: the view tree sees a key before
 * the Activity, so the topmost modal (the one holding focus) takes Back
 * ahead of the `OnBackPressedDispatcher` callbacks — the stack presenters
 * outside it, then `RustSystemBack`'s `on_back` handlers. While the soft keyboard is up, the
 * IME consumes the first Back (to hide itself) before any view sees it.
 *
 * Both phases of a dismiss key are consumed (the Activity would otherwise
 * track the down and act on the up); `on_dismiss` fires on the up, as a
 * dialog cancels, and not for a canceled key (an aborted back gesture) nor
 * for a key whose down a field below claimed ([downClaimedBelow]).
 *
 * [dismissPtr] is the handle of the overlay's `OverlayDismissCallback`
 * from `create_portal`; `release_portal` frees it, and a key after that
 * finds nothing.
 */
class RustModalOverlay(context: Context, private val dismissPtr: Long) : FrameLayout(context) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)

    /**
     * Whether something below claimed the DOWN of the dismiss key in flight.
     * A field's `on_key_down` runs on the down; if it claimed the key
     * (`KeyOutcome::PreventDefault`, e.g. a field closing its own dropdown on
     * Escape) the matching up must not dismiss either — iOS, macOS and web
     * keep the overlay open for a prevented Escape.
     */
    private var downClaimedBelow = false

    /**
     * Whether the portal traps focus right now. A portal with an `on_dismiss`
     * is built as this class either way, so a live `trap_focus` only writes
     * this; off, Back and Escape pass it by as they do a plain overlay.
     */
    var modal = true

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val dismissKey = event.keyCode == KeyEvent.KEYCODE_BACK || event.keyCode == KeyEvent.KEYCODE_ESCAPE
        val claimed = super.dispatchKeyEvent(event)
        if (dismissKey && event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
            downClaimedBelow = claimed
        }
        if (claimed) return true
        if (!dismissKey || dismissPtr == 0L || !(modal || overModal())) return false
        if (event.action == KeyEvent.ACTION_UP) {
            val claimedDown = downClaimedBelow
            downClaimedBelow = false
            if (claimedDown) return true
            // Back goes one step: in a stack inside the topmost overlay, else
            // the portal's `on_back`. Escape dismisses.
            if (!event.isCanceled) {
                if (event.keyCode != KeyEvent.KEYCODE_BACK) {
                    nativeDismiss(dismissPtr)
                } else if (!RustStackPresenter.backWithin(topmostOverlay())) {
                    nativeBack(dismissPtr)
                }
            }
        }
        return true
    }

    /** The last shown overlay added to the window after this one, or this. */
    private fun topmostOverlay(): View {
        val window = parent as? ViewGroup ?: return this
        for (i in window.childCount - 1 downTo window.indexOfChild(this) + 1) {
            val child = window.getChildAt(i)
            if (child is RustModalOverlay && child.visibility == View.VISIBLE) return child
        }
        return this
    }

    /** Whether a shown modal overlay sits under this one. */
    private fun overModal(): Boolean {
        val window = parent as? ViewGroup ?: return false
        for (i in 0 until window.indexOfChild(this)) {
            val child = window.getChildAt(i)
            if (child is RustModalOverlay && child.modal && child.visibility == View.VISIBLE) return true
        }
        return false
    }

    private external fun nativeDismiss(ptr: Long)

    private external fun nativeBack(ptr: Long)
}
