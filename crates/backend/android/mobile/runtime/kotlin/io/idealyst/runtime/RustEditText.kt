package io.idealyst.runtime

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.EditText

/**
 * The `EditText` behind `text_input` / `text_area`
 * (`imp/primitives/text_input.rs`): a plain `EditText` except that it leaves
 * an unmodified Escape alone.
 *
 * From API 37, `TextView.doKeyDown` takes Escape itself: with focus, it
 * clears the field's focus, hides the keyboard and reports the key handled.
 * The key then never travels on, so it cannot do what Escape does in a
 * field on every other backend (and on Android up to API 36): reach the
 * enclosing modal's `RustModalOverlay`, which closes the overlay, or the
 * app's key listeners. A modal whose field held focus stayed open, with the
 * field blurred.
 *
 * The field's `on_key_down` still sees Escape first: a `View.OnKeyListener`
 * (`RustKeyListener`) runs before `onKeyDown`, so an author who claims
 * Escape (closing a suggestion list, say) still stops it there.
 *
 * It also reports selection moves: `EditText` has no selection listener,
 * only the `onSelectionChanged` override, which runs for every change —
 * typing, the arrow keys, a tap, a drag of the handles, `setSelection`.
 * `selectionPtr` is a leaked Rust `SelectionCallback` (0 until a
 * `text_area` asks for `on_selection_change`).
 *
 * The `rich-text` SDK's editor sets `richPtr` (its engine, 0 otherwise):
 * a tap on a [RustChipSpan] reports the chip, and copy or cut of a
 * selection puts the text the chips stand for on the clipboard instead of
 * their U+FFFC characters.
 *
 * And it takes the soft keyboard with it when it leaves the window while the
 * keyboard serves it (see [onDetachedFromWindow]).
 *
 * A `text_area` with a return key other than `Default` sets [enterAction]:
 * `TextView` gives every multi-line field `IME_FLAG_NO_ENTER_ACTION`, which
 * makes the soft keyboard show a newline key whatever `imeOptions` says.
 * Clearing the flag shows the labelled action key (Send) instead, and its
 * press arrives as an editor action (`RustKeyListener.onEditorAction`).
 */
class RustEditText(context: Context) : EditText(context) {
    @JvmField
    var enterAction: Boolean = false

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
        val connection = super.onCreateInputConnection(outAttrs)
        if (enterAction) {
            outAttrs.imeOptions = outAttrs.imeOptions and EditorInfo.IME_FLAG_NO_ENTER_ACTION.inv()
        }
        return connection
    }

    @JvmField
    var selectionPtr: Long = 0

    override fun onSelectionChanged(selStart: Int, selEnd: Int) {
        super.onSelectionChanged(selStart, selEnd)
        // The superclass constructor runs this before the field is
        // initialized, while `selectionPtr` still reads 0.
        if (selectionPtr != 0L) nativeSelectionChanged(selectionPtr, selStart, selEnd)
    }

    private external fun nativeSelectionChanged(ptr: Long, start: Int, end: Int)

    @JvmField
    var richPtr: Long = 0

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val handled = super.onTouchEvent(event)
        if (richPtr != 0L && event.actionMasked == MotionEvent.ACTION_UP) {
            chipAt(event.x, event.y)?.let { nativeChipPressed(richPtr, it) }
        }
        return handled
    }

    /** The index of the chip under (x, y) in view coordinates. */
    private fun chipAt(x: Float, y: Float): Int? {
        val layout = layout ?: return null
        val text = text ?: return null
        val lx = x - totalPaddingLeft + scrollX
        val ly = y - totalPaddingTop + scrollY
        val line = layout.getLineForVertical(ly.toInt())
        val offset = layout.getOffsetForHorizontal(line, lx)
        for (i in intArrayOf(offset, offset - 1)) {
            if (i < 0 || i >= text.length || text[i] != '\uFFFC') continue
            if (text.getSpans(i, i + 1, RustChipSpan::class.java).isEmpty()) continue
            val left = layout.getPrimaryHorizontal(i)
            val right = if (i + 1 < text.length) layout.getPrimaryHorizontal(i + 1) else layout.getLineRight(line)
            if (lx >= minOf(left, right) && lx <= maxOf(left, right)) return i
        }
        return null
    }

    override fun onTextContextMenuItem(id: Int): Boolean {
        if (richPtr != 0L && (id == android.R.id.copy || id == android.R.id.cut)) {
            val a = minOf(selectionStart, selectionEnd)
            val b = maxOf(selectionStart, selectionEnd)
            if (a >= 0 && b > a) {
                val source = nativeCopyText(richPtr, a, b)
                val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                clipboard.setPrimaryClip(ClipData.newPlainText(null, source))
                if (id == android.R.id.cut) text?.delete(a, b)
                return true
            }
        }
        return super.onTextContextMenuItem(id)
    }

    private external fun nativeChipPressed(ptr: Long, index: Int)
    private external fun nativeCopyText(ptr: Long, start: Int, end: Int): String

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean =
        if (passesOn(keyCode, event)) false else super.onKeyDown(keyCode, event)

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean =
        if (passesOn(keyCode, event)) false else super.onKeyUp(keyCode, event)

    private fun passesOn(keyCode: Int, event: KeyEvent): Boolean =
        keyCode == KeyEvent.KEYCODE_ESCAPE && event.hasNoModifiers()

    /**
     * A field removed while it is typed into (an inline cell editor that
     * saved, a dialog that closed, a screen swapped out) hides the keyboard,
     * as iOS does. Android moves focus to the window's root but leaves the
     * keyboard up, serving nothing.
     *
     * The check is the input method's, not `isFocused`: `ViewGroup.removeView`
     * clears a focused child's focus BEFORE detaching it, so by now the field
     * is never focused, while the input method still serves it until another
     * text view takes focus. A field detached after focus moved to another
     * field is no longer served and leaves that field's keyboard alone. Runs
     * before `super`, while the window token is still the field's.
     */
    override fun onDetachedFromWindow() {
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        val token = windowToken
        if (imm != null && token != null && (isFocused || imm.isActive(this))) {
            imm.hideSoftInputFromWindow(token, 0)
        }
        super.onDetachedFromWindow()
    }
}
