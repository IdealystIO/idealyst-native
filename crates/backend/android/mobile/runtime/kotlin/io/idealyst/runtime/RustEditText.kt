package io.idealyst.runtime

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.provider.OpenableColumns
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
 * `selectionPtr` is the handle of a Rust `SelectionCallback` the field
 * owns (0 until a `text_area` asks for `on_selection_change`).
 *
 * The `rich-text` SDK's editor sets `richPtr` (its engine, 0 otherwise):
 * a tap on a [RustChipSpan] reports the chip, and copy or cut of a
 * selection puts the text the chips stand for on the clipboard instead of
 * their U+FFFC characters.
 *
 * And it takes the soft keyboard with it when it leaves the window while the
 * keyboard serves it (see [onDetachedFromWindow]).
 *
 * A field with `on_paste` sets [pastePtr] (the handle of a Rust
 * `PasteCallback` the field owns, 0 otherwise): a paste first hands the clip's images and files to it
 * ([pasteFiles]).
 *
 * A `text_area` with a return key other than `Default` sets [enterAction]:
 * `TextView` gives every multi-line field `IME_FLAG_NO_ENTER_ACTION`, which
 * makes the soft keyboard show a newline key whatever `imeOptions` says.
 * Clearing the flag shows the labelled action key (Send) instead, and its
 * press arrives as an editor action (`RustKeyListener.onEditorAction`).
 */
class RustEditText(context: Context) : EditText(context) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)

    init {
        // The theme's field size (18sp), held in dp: the framework scales
        // text for the OS text size itself, under the app's clamp, so a
        // size in sp would be scaled a second time by Android, and an app
        // that turned the setting off would still see it. Mirrors the
        // backend's `StyleOps::unstyled_input_font_size`.
        setTextSize(android.util.TypedValue.COMPLEX_UNIT_DIP, RustViewFactory.UNSTYLED_INPUT_DP)
    }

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

    @JvmField
    var pastePtr: Long = 0

    override fun onTextContextMenuItem(id: Int): Boolean {
        // The menu's Paste and a hardware Ctrl+V both arrive here.
        if (pastePtr != 0L && (id == android.R.id.paste || id == android.R.id.pasteAsPlainText) && pasteFiles()) {
            return true
        }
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

    /**
     * Hand the clip's non-text items (a screenshot, a file: a content URI
     * whose type isn't text) to `on_paste`, reading each one's bytes now,
     * while the clip grants access to them. Returns false when the clip has
     * none, so the stock paste runs. Otherwise the clip's text is inserted
     * here, unless the handler skipped it: the stock paste would also turn
     * each image's URI into text.
     */
    private fun pasteFiles(): Boolean {
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return false
        val clip = clipboard.primaryClip ?: return false
        val resolver = context.contentResolver
        val names = ArrayList<String?>()
        val mimes = ArrayList<String>()
        val datas = ArrayList<ByteArray>()
        val texts = StringBuilder()
        for (i in 0 until clip.itemCount) {
            val item = clip.getItemAt(i)
            val uri = item.uri
            val type = uri?.let { resolver.getType(it) }
            if (uri != null && type != null && !type.startsWith("text/")) {
                val bytes = try {
                    resolver.openInputStream(uri)?.use { it.readBytes() }
                } catch (e: Exception) {
                    null
                } ?: continue
                names.add(displayName(uri))
                mimes.add(type)
                datas.add(bytes)
            } else {
                item.text?.let { texts.append(it) }
            }
        }
        if (datas.isEmpty()) return false
        val insert = nativePaste(pastePtr, names.toTypedArray(), mimes.toTypedArray(), datas.toTypedArray(), texts.isNotEmpty())
        val editable = text
        if (insert && texts.isNotEmpty() && editable != null) {
            val a = maxOf(0, minOf(selectionStart, selectionEnd))
            val b = maxOf(0, maxOf(selectionStart, selectionEnd))
            editable.replace(a, b, texts)
        }
        return true
    }

    private fun displayName(uri: android.net.Uri): String? = try {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    } catch (e: Exception) {
        null
    }

    private external fun nativePaste(
        ptr: Long,
        names: Array<String?>,
        mimes: Array<String>,
        datas: Array<ByteArray>,
        hasText: Boolean,
    ): Boolean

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
