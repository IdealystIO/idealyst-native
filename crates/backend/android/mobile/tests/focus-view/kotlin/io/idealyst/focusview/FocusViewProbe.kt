package io.idealyst.focusview

import android.app.Activity
import android.content.Context
import android.util.Log
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import io.idealyst.runtime.RustView

/**
 * Drives the focused `RustView`'s input connection the way a soft keyboard
 * does, which `adb input` cannot: a commit, a composition and its finish, a
 * commit that ends a composition, a delete, a return and the Paste action.
 * `run.sh` reads what reached `on_text` from the app's status line; this
 * checks the connection itself and logs `[focus-view]` lines.
 */
object FocusViewProbe {
    private const val TAG = "idealyst"
    private var failed = 0

    private fun check(name: String, ok: Boolean) {
        Log.i(TAG, "[focus-view] ${if (ok) "PASS" else "FAIL"} $name")
        if (!ok) failed++
    }

    @JvmStatic
    fun run(context: Context): Int {
        failed = 0
        val focused = (context as? Activity)?.currentFocus
        check("a RustView holds focus", focused is RustView)
        val view = focused as? RustView ?: return failed
        check("it is a text editor", view.onCheckIsTextEditor())
        val info = EditorInfo()
        val ic: InputConnection? = view.onCreateInputConnection(info)
        check("it raises an input connection", ic != null)
        check("TYPE_NULL", info.inputType == 0)
        ic ?: return failed
        ic.commitText("ab", 1)
        ic.setComposingText("に", 1)
        ic.setComposingText("日本", 1)
        ic.finishComposingText()
        ic.setComposingText("z", 1)
        ic.commitText("Z", 1)
        ic.deleteSurroundingText(1, 0)
        ic.commitText("\n", 1)
        check("Paste is handled", ic.performContextMenuAction(android.R.id.paste))
        Log.i(TAG, "[focus-view] DONE $failed failed")
        return failed
    }
}
