package io.idealyst.runtime

import android.view.View

/**
 * `View.OnClickListener` whose `onClick` dispatches into Rust via a
 * cached native handle.
 *
 * The backend's `create_button` registers the click closure in
 * `callback_registry`, owned by the button, and hands its handle to this
 * listener. On every click we trampoline back to `nativeInvoke`, which
 * looks the handle up and runs the closure on the UI thread.
 *
 * Lifetime: the button's release frees the closure; a click that arrives
 * after that finds nothing. `nativeDrop` frees it early and is unused.
 */
class RustClickListener(private val nativePtr: Long) : View.OnClickListener {
    override fun onClick(v: View?) {
        nativeInvoke(nativePtr)
    }

    private external fun nativeInvoke(ptr: Long)

    @Suppress("unused")
    private external fun nativeDrop(ptr: Long)
}
