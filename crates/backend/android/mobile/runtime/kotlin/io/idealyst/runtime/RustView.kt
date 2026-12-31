package io.idealyst.runtime

import android.content.Context
import android.graphics.Rect
import android.os.Build
import android.os.SystemClock
import android.text.InputType
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout

/**
 * A `view`: the `FrameLayout` the layout pass positions by its margins
 * ([RustViewFactory.view]). Every view is one, and on a view that never asks
 * for focus it behaves exactly as a `FrameLayout`: [focusPtr] stays 0 and
 * every override defers to `super`.
 *
 * A focusable `view` (`view(focusable = …)`, the Rust side is
 * `backend-android-mobile`'s `imp/focus_view.rs`) is focusable in touch mode,
 * and:
 *
 * - **Focus.** A primary press on it or inside it focuses it
 *   ([dispatchTouchEvent], on the down, so a child that takes focus on its
 *   own release, a text field, still wins). Its own focus changes reach
 *   `nativeFocusChanged` from [onFocusChanged]: the view's one
 *   `OnFocusChangeListener` slot belongs to the style states.
 * - **Keys.** While it holds focus, [dispatchKeyEvent] hands every key down
 *   and up to `nativeFocusKey` first; `true` swallows the key (the view or the
 *   app prevented it, or it became `on_text`). Back is never offered: it is
 *   the system's navigation, not a key the view can claim.
 * - **Text.** With `on_text` ([takesText]) the view is a text editor to the
 *   input method: [onCreateInputConnection] returns a [Connection] with
 *   `TYPE_NULL`, the type terminals use, so the soft keyboard sends plain key
 *   events where it can and does not predict or correct. What it commits
 *   arrives through [Connection.commitText]; a composition is held, not
 *   drawn, and committed as one `Ime` text. Taking focus raises the soft
 *   keyboard; losing it to a view that is not a text editor lowers it.
 *
 * The native signatures must match `imp/jni_exports.rs`: JNI binds by NAME
 * only, so a drifted parameter list would pass garbage instead of failing.
 */
class RustView(context: Context) : FrameLayout(context) {
    /** The handle of the native focus slot (`imp/focus_view.rs`), 0 until
     *  the framework installs one. The view's release frees the slot, so a
     *  late event on a detached view finds nothing. */
    private var focusPtr = 0L

    /** `view(focusable = …)` is on. */
    private var focusTarget = false

    /** The view has `on_text`: a text client while it holds focus. */
    private var takesText = false

    /** `view(focusable = …)` is on: a press on this view takes focus, so it
     *  owns the press even with no press handler. */
    fun isFocusTarget(): Boolean = focusTarget

    fun getFocusPtr(): Long = focusPtr

    fun setFocusPtr(ptr: Long) {
        focusPtr = ptr
    }

    /** `InputOps::set_focusable`. Turning it off while focused blurs. */
    fun setFocusTarget(on: Boolean) {
        focusTarget = on
        isFocusable = on
        isFocusableInTouchMode = on
        // The view's author draws its focus (`on_focus_change`); Android's
        // translucent default highlight would cover the whole view.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) defaultFocusHighlightEnabled = false
        if (!on && isFocused) clearFocus()
    }

    /** `InputOps::install_text_handler`. */
    fun setTakesText(on: Boolean) {
        if (takesText == on) return
        takesText = on
        if (isFocused) {
            val imm = imm() ?: return
            imm.restartInput(this)
            if (on) imm.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT)
        }
    }

    override fun onCheckIsTextEditor(): Boolean = takesText && focusTarget

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
        if (!takesText || !focusTarget || focusPtr == 0L) return null
        outAttrs.inputType = InputType.TYPE_NULL
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        return Connection(this)
    }

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        if (!RustPointerEvents.takes(this, ev)) return false
        if (ev.actionMasked == MotionEvent.ACTION_DOWN && focusTarget && !isFocused && isPrimary(ev)) {
            requestFocus()
        }
        return super.dispatchTouchEvent(ev)
    }

    private fun isPrimary(ev: MotionEvent): Boolean {
        // A finger or stylus has no buttons; a mouse presses its primary.
        val buttons = ev.buttonState
        return buttons == 0 || (buttons and MotionEvent.BUTTON_PRIMARY) != 0
    }

    override fun onFocusChanged(gainFocus: Boolean, direction: Int, previouslyFocusedRect: Rect?) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect)
        if (gainFocus && takesText) {
            // On the next turn: the input method switches to the newly
            // focused view after this callback, and showSoftInput for a view
            // it doesn't serve yet is ignored.
            post { if (isFocused && takesText) imm()?.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT) }
        }
        if (!gainFocus && takesText) {
            post {
                val now = rootView?.findFocus()
                val token = windowToken
                if (token != null && (now == null || !now.onCheckIsTextEditor())) {
                    imm()?.hideSoftInputFromWindow(token, 0)
                }
            }
        }
        val ptr = focusPtr
        if (ptr != 0L) nativeFocusChanged(ptr, gainFocus)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val ptr = focusPtr
        if (ptr == 0L || !focusTarget || !isFocused || event.keyCode == KeyEvent.KEYCODE_BACK) {
            return super.dispatchKeyEvent(event)
        }
        when (event.action) {
            KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP -> {
                val soft = (event.flags and KeyEvent.FLAG_SOFT_KEYBOARD) != 0
                val swallowed = nativeFocusKey(
                    ptr,
                    event.action == KeyEvent.ACTION_UP,
                    event.repeatCount > 0,
                    event.keyCode,
                    event.scanCode,
                    event.metaState,
                    event.unicodeChar,
                    soft,
                )
                if (swallowed) return true
            }
            KeyEvent.ACTION_MULTIPLE -> {
                // Text with no key behind it (`KEYCODE_UNKNOWN` + characters).
                val chars = event.characters
                if (event.keyCode == KeyEvent.KEYCODE_UNKNOWN && chars != null && takesText) {
                    nativeFocusText(ptr, chars, SOURCE_TYPED)
                    return true
                }
            }
        }
        return super.dispatchKeyEvent(event)
    }

    private fun imm(): InputMethodManager? =
        context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager

    internal fun deliverText(text: String, source: Int) {
        val ptr = focusPtr
        if (ptr != 0L && takesText && text.isNotEmpty()) nativeFocusText(ptr, text, source)
    }

    internal fun deliverPaste() {
        val ptr = focusPtr
        if (ptr != 0L && takesText) nativeFocusPaste(ptr)
    }

    /**
     * The input method's side of a text-taking view. `TYPE_NULL` with no
     * editable text behind it (`BaseInputConnection` in dummy mode, whose own
     * commit would turn text into key events and lose where it came from):
     *
     * - [commitText] is `Typed` text, or `Ime` when it ends a composition. A
     *   `"\n"` is the soft keyboard's return, sent as an Enter key (a key,
     *   never text).
     * - [setComposingText] is held, not drawn (commit-only);
     *   [finishComposingText] commits what is held.
     * - [deleteSurroundingText] has no text to delete: each character before
     *   the cursor is a soft Backspace key, after it a soft Delete.
     * - [performContextMenuAction] Paste reads the clipboard natively.
     */
    private class Connection(private val view: RustView) : BaseInputConnection(view, false) {
        private var composing: String? = null

        override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
            composing = text?.toString()
            return true
        }

        override fun setComposingRegion(start: Int, end: Int): Boolean = true

        override fun finishComposingText(): Boolean {
            val held = composing
            composing = null
            if (!held.isNullOrEmpty()) view.deliverText(held, SOURCE_IME)
            return true
        }

        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            val composed = composing != null
            composing = null
            val t = text?.toString() ?: return true
            val parts = t.split('\n')
            parts.forEachIndexed { i, part ->
                if (i > 0) softKey(KeyEvent.KEYCODE_ENTER)
                if (part.isNotEmpty()) view.deliverText(part, if (composed) SOURCE_IME else SOURCE_TYPED)
            }
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            repeat(beforeLength) { softKey(KeyEvent.KEYCODE_DEL) }
            repeat(afterLength) { softKey(KeyEvent.KEYCODE_FORWARD_DEL) }
            return true
        }

        override fun performContextMenuAction(id: Int): Boolean {
            if (id == android.R.id.paste || id == android.R.id.pasteAsPlainText) {
                view.deliverPaste()
                return true
            }
            return super.performContextMenuAction(id)
        }

        /** A down and up of [code] from the soft keyboard, through the
         *  normal key path (the view's handlers and the app's). */
        private fun softKey(code: Int) {
            val now = SystemClock.uptimeMillis()
            val flags = KeyEvent.FLAG_SOFT_KEYBOARD or KeyEvent.FLAG_KEEP_TOUCH_MODE
            for (action in intArrayOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) {
                sendKeyEvent(KeyEvent(now, now, action, code, 0, 0, KeyCharacterMap.VIRTUAL_KEYBOARD, 0, flags))
            }
        }
    }

    private external fun nativeFocusKey(
        ptr: Long,
        up: Boolean,
        repeat: Boolean,
        keyCode: Int,
        scanCode: Int,
        metaState: Int,
        unicodeChar: Int,
        soft: Boolean,
    ): Boolean

    private external fun nativeFocusText(ptr: Long, text: String, source: Int)

    private external fun nativeFocusPaste(ptr: Long)

    private external fun nativeFocusChanged(ptr: Long, focused: Boolean)

    companion object {
        /** `TextEventSource::Typed` / `Ime`, as `imp/jni_exports.rs` reads them. */
        const val SOURCE_TYPED = 0
        const val SOURCE_IME = 1
    }
}
