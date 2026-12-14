package io.idealyst.webview

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Region
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.MotionEvent
import android.webkit.JavascriptInterface
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout

/**
 * The JVM half of the `webview` SDK's Android leaf (`src/android.rs`): an
 * `android.webkit.WebView` that reports to Rust by the id it was made
 * with.
 *
 * - `on_load` / `on_error`: the client's `onPageFinished` and a
 *   main-frame `onReceivedError` → `nativeLoad` / `nativeError`. A page
 *   that failed reports the error only, not a load after it.
 * - `on_message`: `window.postMessage` in the page is routed to the
 *   `__idealystBridge` interface by [shim] (a document-start script for
 *   markup, run as the page starts for a URL) → `nativeMessage`, on the
 *   main thread (the bridge is called on a binder thread).
 * - `post_message` and the rest of the ops are driven from Rust
 *   (`evaluateJavascript`, `loadUrl`, `reload`).
 */
@SuppressLint("SetJavaScriptEnabled", "ViewConstructor")
class RustWebView(context: Context, val handle: Long, private val shim: String) : WebView(context) {

    private val main = Handler(Looper.getMainLooper())
    /** The current navigation failed: its `onPageFinished` is not a load. */
    private var failed = false

    init {
        settings.javaScriptEnabled = true
        settings.domStorageEnabled = true
        addJavascriptInterface(Bridge(), "__idealystBridge")
        webViewClient = Client()
    }

    private inner class Bridge {
        @JavascriptInterface
        fun postMessage(message: String) {
            main.post { nativeMessage(handle, message) }
        }
    }

    private inner class Client : WebViewClient() {
        override fun onPageStarted(view: WebView, url: String?, favicon: Bitmap?) {
            failed = false
            view.evaluateJavascript(shim, null)
        }

        override fun onPageFinished(view: WebView, url: String?) {
            // Idempotent: a page that replaced `window` after the start
            // gets the shim now.
            view.evaluateJavascript(shim, null)
            if (!failed) nativeLoad(handle)
        }

        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
            if (!request.isForMainFrame) return
            failed = true
            nativeError(handle)
        }
    }

    companion object {
        @JvmStatic
        private external fun nativeLoad(id: Long)

        @JvmStatic
        private external fun nativeError(id: Long)

        @JvmStatic
        private external fun nativeMessage(id: Long, message: String)
    }
}

/**
 * The clip a web view sits in over the GPU shell's surface
 * (`render_api::native_view`). It stands at the part of the node its
 * scrolling ancestors leave visible (its own bounds clip the page), the
 * page inside it at the node's whole frame. What the engine painted over
 * the page are holes: they are not drawn and take no touch, so a panel or
 * menu drawn above the page shows through it and gets its own touches.
 */
class RustNativeClip(context: Context) : FrameLayout(context) {

    /** Left, top, right, bottom of each hole, in this view's pixels. */
    private var holes = FloatArray(0)

    init {
        clipChildren = true
        visibility = GONE
    }

    /**
     * Stand at (`x`, `y`, `width`, `height`) in the parent (a
     * `FrameLayout`), the page at (`px`, `py`, `pw`, `ph`) inside, with
     * `holes` cut out; all in pixels.
     */
    fun place(x: Int, y: Int, width: Int, height: Int, px: Int, py: Int, pw: Int, ph: Int, holes: FloatArray) {
        this.holes = holes
        val lp = (layoutParams as? FrameLayout.LayoutParams) ?: FrameLayout.LayoutParams(width, height)
        lp.width = width
        lp.height = height
        lp.leftMargin = x
        lp.topMargin = y
        layoutParams = lp
        val page = getChildAt(0)
        if (page != null) {
            val plp = (page.layoutParams as? FrameLayout.LayoutParams) ?: FrameLayout.LayoutParams(pw, ph)
            plp.width = pw
            plp.height = ph
            plp.leftMargin = px
            plp.topMargin = py
            page.layoutParams = plp
        }
        visibility = VISIBLE
        invalidate()
    }

    fun hide() {
        visibility = GONE
    }

    private fun inHole(x: Float, y: Float): Boolean {
        var i = 0
        while (i + 3 < holes.size) {
            if (x >= holes[i] && x < holes[i + 2] && y >= holes[i + 1] && y < holes[i + 3]) return true
            i += 4
        }
        return false
    }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        if (ev.actionMasked == MotionEvent.ACTION_DOWN && inHole(ev.x, ev.y)) return false
        return super.dispatchTouchEvent(ev)
    }

    @Suppress("DEPRECATION")
    override fun dispatchDraw(canvas: Canvas) {
        if (holes.isEmpty()) {
            super.dispatchDraw(canvas)
            return
        }
        val saved = canvas.save()
        var i = 0
        while (i + 3 < holes.size) {
            if (Build.VERSION.SDK_INT >= 26) {
                canvas.clipOutRect(holes[i], holes[i + 1], holes[i + 2], holes[i + 3])
            } else {
                canvas.clipRect(holes[i], holes[i + 1], holes[i + 2], holes[i + 3], Region.Op.DIFFERENCE)
            }
            i += 4
        }
        super.dispatchDraw(canvas)
        canvas.restoreToCount(saved)
    }
}
