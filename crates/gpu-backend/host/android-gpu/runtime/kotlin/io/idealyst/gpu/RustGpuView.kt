package io.idealyst.gpu

import android.app.Activity
import android.content.Context
import android.content.res.Configuration
import android.graphics.Rect
import android.os.Build
import android.os.Looper
import android.text.InputType
import android.view.ActionMode
import android.view.Choreographer
import android.view.KeyEvent
import android.view.Menu
import android.view.MenuItem
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsAnimation
import android.view.WindowManager
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager

/**
 * The full-screen view of `host-android-gpu`: a `SurfaceView` the wgpu
 * renderer draws into, and the JVM half of the shell. It owns nothing
 * but the Android plumbing; every decision is made in Rust.
 *
 * - Surface lifecycle (`SurfaceHolder.Callback`) → create, resize or
 *   drop the wgpu surface.
 * - `Choreographer` frames, posted only while the Rust side asks for
 *   them (`requestFrame`; `nativeFrame` returns whether to keep going),
 *   so an idle app draws nothing.
 * - Touches → `nativeTouch` with every pointer of the event, in px.
 * - The soft keyboard: this view is the text editor the IME connects
 *   to; `setKeyboardShown` raises and lowers it as Rust's focused input
 *   changes, and `raiseKeyboard` brings it back when the focused input is
 *   pressed after the user closed it. A hardware keyboard arrives through `onKeyDown`.
 *   `setEditorInfo` gives the keyboard the focused field's look (its
 *   layout, mask and return key, the native backend's `EditorInfo` for
 *   that field), read in `onCreateInputConnection`. Edits through the
 *   `InputConnection` reach Rust marked as the soft keyboard's.
 * - The window's system-bar and cutout insets → `nativeInsets`, with
 *   the view's rect in the window, so Rust can work out the safe area.
 * - The IME's inset → `nativeKeyboard`, on every insets change and at
 *   each phase of the keyboard's slide (API 30+). The window is laid
 *   out edge to edge there, since the insets reach this view only then,
 *   and it does not resize or pan for the keyboard: the engine keeps the
 *   focused input clear itself, as on iOS. Before API 30 there is no IME
 *   inset, so the window resizes to the space above the keyboard
 *   instead.
 * - The edit menu: Android's floating text toolbar (a `TYPE_FLOATING`
 *   `ActionMode`), shown, moved and hidden by `showEditMenu` /
 *   `hideEditMenu` as the engine's menu changes, with the platform's own
 *   items and words; a picked item → `nativeEditCommand`, the toolbar
 *   closing (Back, a tap outside it) → `nativeEditMenuClosed`.
 * - Window visibility and focus → app visible / focused.
 *
 * One instance per process; the Rust side keeps its state in a
 * main-thread slot, so the natives carry no handle.
 */
class RustGpuView(context: Context) : SurfaceView(context), SurfaceHolder.Callback,
    Choreographer.FrameCallback {

    private var framePosted = false

    init {
        holder.addCallback(this)
        isFocusable = true
        isFocusableInTouchMode = true
        val window = (context as? Activity)?.window
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            // Edge to edge: with the decor fitting the system bars it
            // consumes the window insets before this view sees them, so
            // neither the IME inset nor its animation reaches us and the
            // keyboard covers the focused field. The engine draws under
            // the bars and pads by the safe area reported below instead.
            window?.setDecorFitsSystemWindows(false)
            window?.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING)
            setWindowInsetsAnimationCallback(ImeAnimation())
        } else {
            window?.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
        }
    }

    private val density: Float
        get() = resources.displayMetrics.density

    // ---- surface ----------------------------------------------------

    override fun surfaceCreated(holder: SurfaceHolder) {
        // `surfaceChanged` always follows with the size; the surface is
        // created there.
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        reportInsets()
        nativeSurfaceChanged(holder.surface, width, height, density)
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        nativeSurfaceDestroyed()
    }

    // ---- frames -----------------------------------------------------

    /** Ask for a frame. Safe from any thread. */
    fun requestFrame() {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            postFrame()
        } else {
            post { postFrame() }
        }
    }

    private fun postFrame() {
        if (!framePosted) {
            framePosted = true
            Choreographer.getInstance().postFrameCallback(this)
        }
    }

    override fun doFrame(frameTimeNanos: Long) {
        framePosted = false
        if (nativeFrame()) {
            postFrame()
        }
    }

    // ---- touch ------------------------------------------------------

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val n = event.pointerCount
        val ids = IntArray(n)
        val xs = FloatArray(n)
        val ys = FloatArray(n)
        for (i in 0 until n) {
            ids[i] = event.getPointerId(i)
            xs[i] = event.getX(i)
            ys[i] = event.getY(i)
        }
        nativeTouch(event.actionMasked, event.actionIndex, ids, xs, ys, density)
        return true
    }

    // ---- keyboard ---------------------------------------------------

    /** Raise or lower the soft keyboard. Main thread. */
    fun setKeyboardShown(shown: Boolean) {
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        if (shown) {
            requestFocus()
            imm.restartInput(this)
            imm.showSoftInput(this, 0)
        } else {
            imm.hideSoftInputFromWindow(windowToken, 0)
        }
    }

    /**
     * Show the keyboard for the input that already has focus, after the
     * user closed it (Back). Keeps the edit session: no `restartInput`, so
     * a composition in progress survives. A no-op while it is up.
     */
    fun raiseKeyboard() {
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        requestFocus()
        imm.showSoftInput(this, 0)
    }

    /** The focused field's `EditorInfo.inputType` (Rust's `editor_info_policy`). */
    private var editorInputType = InputType.TYPE_CLASS_TEXT
    /** The focused field's `EditorInfo.imeOptions`: the return key's action. */
    private var editorImeOptions = 0

    /**
     * Give the keyboard the focused field's look. Rust calls this before
     * showing the keyboard for a field (whose `restartInput` reads it), and
     * with `restart` when the look changes while the keyboard is up (a live
     * keyboard kind), so the keyboard starts over with it. Main thread.
     */
    fun setEditorInfo(inputType: Int, imeOptions: Int, restart: Boolean) {
        editorInputType = inputType
        editorImeOptions = imeOptions
        if (restart && hasFocus()) {
            val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
            imm.restartInput(this)
        }
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = editorInputType
        // No full-screen extract UI in landscape: the app draws its own
        // field, and the extract view would hide it.
        outAttrs.imeOptions = editorImeOptions or EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        return Connection(this)
    }

    private class Connection(private val view: RustGpuView) : BaseInputConnection(view, false) {
        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            if (text != null && text.isNotEmpty()) {
                view.nativeCommitText(text.toString(), true)
            }
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            view.nativeDeleteSurrounding(beforeLength, afterLength)
            return true
        }

        // The keyboard's own key presses (Enter, backspace on some
        // keyboards), and its action key: `performEditorAction` sends Enter
        // through here.
        override fun sendKeyEvent(event: KeyEvent): Boolean {
            if (event.action == KeyEvent.ACTION_DOWN) {
                view.handleKeyDown(event, true)
            }
            return true
        }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean =
        handleKeyDown(event, event.flags and KeyEvent.FLAG_SOFT_KEYBOARD != 0) || super.onKeyDown(keyCode, event)

    /**
     * A key press from a hardware keyboard or the IME. `soft`: the soft
     * keyboard sent it, so a text area's return key types a line break
     * unless it is labelled (the field hears where the key came from).
     */
    internal fun handleKeyDown(event: KeyEvent, soft: Boolean): Boolean {
        // The meta state carries a hardware keyboard's modifiers: Ctrl+C
        // is a shortcut, Shift+arrow selects.
        if (nativeKeyCode(event.keyCode, event.metaState, soft)) {
            return true
        }
        // A shortcut the app didn't take types nothing.
        if (event.isCtrlPressed || event.isMetaPressed) {
            return false
        }
        val ch = event.unicodeChar
        if (ch != 0 && !Character.isISOControl(ch)) {
            return nativeCommitText(String(Character.toChars(ch)), soft)
        }
        return false
    }

    // ---- edit menu --------------------------------------------------

    private var editMenu: ActionMode? = null
    private val editMenuRect = Rect()
    private var editMenuCommands = 0

    /**
     * Show the floating text toolbar over the selection, or move and
     * refill the one showing. The rect is in logical px; `commands` has
     * one bit per item of [EDIT_ITEMS] (Rust's `menu_policy`). Updating
     * in place rather than restarting keeps `nativeEditMenuClosed` for a
     * real close. Main thread.
     */
    fun showEditMenu(left: Float, top: Float, right: Float, bottom: Float, commands: Int) {
        val d = density
        editMenuRect.set((left * d).toInt(), (top * d).toInt(), (right * d).toInt(), (bottom * d).toInt())
        editMenuCommands = commands
        val mode = editMenu
        if (mode != null) {
            mode.invalidate()
            mode.invalidateContentRect()
        } else {
            editMenu = startActionMode(EditMenuCallback(), ActionMode.TYPE_FLOATING)
        }
    }

    /** Close the toolbar, if one is showing. Main thread. */
    fun hideEditMenu() {
        editMenu?.finish()
    }

    private inner class EditMenuCallback : ActionMode.Callback2() {
        override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean = true

        override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean {
            menu.clear()
            EDIT_ITEMS.forEachIndexed { bit, (id, title) ->
                if (editMenuCommands and (1 shl bit) != 0) {
                    menu.add(Menu.NONE, id, bit, title).setShowAsAction(MenuItem.SHOW_AS_ACTION_ALWAYS)
                }
            }
            return true
        }

        override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean {
            val bit = EDIT_ITEMS.indexOfFirst { it.first == item.itemId }
            if (bit < 0) return false
            nativeEditCommand(1 shl bit)
            mode.finish()
            return true
        }

        override fun onDestroyActionMode(mode: ActionMode) {
            if (editMenu === mode) editMenu = null
            nativeEditMenuClosed()
        }

        override fun onGetContentRect(mode: ActionMode, view: View, outRect: Rect) {
            outRect.set(editMenuRect)
        }
    }

    // ---- insets -----------------------------------------------------

    override fun onApplyWindowInsets(insets: WindowInsets): WindowInsets {
        reportInsets()
        reportKeyboard(IME_APPLY, 0)
        return super.onApplyWindowInsets(insets)
    }

    /**
     * Forwards each phase of an IME slide; Rust decides which report
     * moves the engine, and on what timing (`insets_policy::ImeReports`).
     */
    private inner class ImeAnimation :
        WindowInsetsAnimation.Callback(DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
        override fun onProgress(
            insets: WindowInsets,
            running: MutableList<WindowInsetsAnimation>,
        ): WindowInsets = insets

        override fun onPrepare(animation: WindowInsetsAnimation) {
            if (isIme(animation)) reportKeyboard(IME_PREPARE, 0)
        }

        override fun onStart(
            animation: WindowInsetsAnimation,
            bounds: WindowInsetsAnimation.Bounds,
        ): WindowInsetsAnimation.Bounds {
            if (isIme(animation)) reportKeyboard(IME_START, animation.durationMillis)
            return bounds
        }

        override fun onEnd(animation: WindowInsetsAnimation) {
            if (isIme(animation)) reportKeyboard(IME_END, 0)
        }

        private fun isIme(animation: WindowInsetsAnimation) =
            animation.typeMask and WindowInsets.Type.ime() != 0
    }

    private fun reportKeyboard(phase: Int, durationMs: Long) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        val insets = rootWindowInsets ?: return
        val ime = insets.getInsets(WindowInsets.Type.ime()).bottom
        val loc = IntArray(2)
        getLocationInWindow(loc)
        val root: View = rootView
        nativeKeyboard(phase, ime, durationMs, loc[0], loc[1], width, height, root.width, root.height, density)
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        if (changed) reportInsets()
    }

    private fun reportInsets() {
        // Window insets from API 23; before that the activity is never
        // edge to edge and there are no cutouts, so the safe area is 0.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return
        val insets = rootWindowInsets ?: return
        val e: IntArray = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val i = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
            intArrayOf(i.left, i.top, i.right, i.bottom)
        } else {
            legacyInsets(insets)
        }
        val loc = IntArray(2)
        getLocationInWindow(loc)
        val root: View = rootView
        nativeInsets(e[0], e[1], e[2], e[3], loc[0], loc[1], width, height, root.width, root.height, density)
    }

    @Suppress("DEPRECATION")
    private fun legacyInsets(insets: WindowInsets): IntArray {
        // The system-window insets include the status and navigation
        // bars; cutouts before API 28 are inside the status bar.
        return intArrayOf(
            insets.systemWindowInsetLeft,
            insets.systemWindowInsetTop,
            insets.systemWindowInsetRight,
            insets.systemWindowInsetBottom,
        )
    }

    // ---- lifecycle --------------------------------------------------

    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(visibility)
        nativeVisible(visibility == View.VISIBLE)
    }

    /** The activity handled a configuration change (the font scale among
     *  them) itself: the app re-reads the OS text size. */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        nativeConfigurationChanged()
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        nativeFocus(hasWindowFocus)
    }

    // ---- natives (host-android-gpu) ---------------------------------

    external fun nativeSurfaceChanged(surface: android.view.Surface, width: Int, height: Int, density: Float)
    external fun nativeSurfaceDestroyed()
    external fun nativeFrame(): Boolean
    external fun nativeTouch(action: Int, actionIndex: Int, ids: IntArray, xs: FloatArray, ys: FloatArray, density: Float)
    external fun nativeCommitText(text: String, soft: Boolean): Boolean
    external fun nativeDeleteSurrounding(before: Int, after: Int)
    external fun nativeKeyCode(keyCode: Int, metaState: Int, soft: Boolean): Boolean
    external fun nativeConfigurationChanged()
    external fun nativeInsets(
        left: Int, top: Int, right: Int, bottom: Int,
        viewX: Int, viewY: Int, viewWidth: Int, viewHeight: Int,
        windowWidth: Int, windowHeight: Int, density: Float,
    )
    private companion object {
        // `insets_policy::ImePhase::from_code`.
        const val IME_APPLY = 0
        const val IME_PREPARE = 1
        const val IME_START = 2
        const val IME_END = 3

        /** The edit menu's items, in `menu_policy`'s bit order. */
        val EDIT_ITEMS = listOf(
            android.R.id.cut to android.R.string.cut,
            android.R.id.copy to android.R.string.copy,
            android.R.id.paste to android.R.string.paste,
            android.R.id.selectAll to android.R.string.selectAll,
        )
    }

    external fun nativeKeyboard(
        phase: Int, imeBottom: Int, durationMs: Long,
        viewX: Int, viewY: Int, viewWidth: Int, viewHeight: Int,
        windowWidth: Int, windowHeight: Int, density: Float,
    )
    external fun nativeVisible(visible: Boolean)
    external fun nativeFocus(focused: Boolean)
    external fun nativeEditCommand(bit: Int)
    external fun nativeEditMenuClosed()
}
