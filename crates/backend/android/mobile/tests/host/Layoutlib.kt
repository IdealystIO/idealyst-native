// Android's own view system on this machine, for the checks that run the
// Kotlin runtime with no device: the layoutlib Android Studio ships, a
// context to build views with, and touch events to dispatch at them. Compiled
// into each check by run.sh.

package io.idealyst.runtime

import android.content.Context
import android.util.DisplayMetrics
import android.util.LongSparseArray
import android.view.MotionEvent
import android.view.MotionEvent.PointerCoords
import android.view.MotionEvent.PointerProperties
import android.view.ViewConfiguration
import com.android.ide.common.rendering.api.ActionBarCallback
import com.android.ide.common.rendering.api.AdapterBinding
import com.android.ide.common.rendering.api.AssetRepository
import com.android.ide.common.rendering.api.ILayoutLog
import com.android.ide.common.rendering.api.ILayoutPullParser
import com.android.ide.common.rendering.api.LayoutlibCallback
import com.android.ide.common.rendering.api.RenderResources
import com.android.ide.common.rendering.api.ResourceReference
import com.android.ide.common.rendering.api.ResourceValue
import com.android.layoutlib.bridge.Bridge
import com.android.layoutlib.bridge.android.BridgeContext
import com.android.layoutlib.bridge.impl.RenderAction
import java.io.File
import java.lang.reflect.Proxy

/** Android's default touch slop at density 1. */
const val TOUCH_SLOP = 8f

fun startLayoutlib(data: String): Context {
    val log = Proxy.newProxyInstance(ILayoutLog::class.java.classLoader, arrayOf(ILayoutLog::class.java)) { _, m, args ->
        // A runtime view reporting to Rust: there is no library to load here.
        if (m.name == "error" && args?.any { it is UnsatisfiedLinkError } != true) {
            println("layoutlib: ${args?.joinToString()}")
            args?.filterIsInstance<Throwable>()?.forEach { it.printStackTrace(System.out) }
        }
        null
    } as ILayoutLog
    val props = File("$data/../build.prop").readLines().filter { '=' in it && !it.startsWith("#") }
        .associate { it.substringBefore('=') to it.substringAfter('=') }
    val natives = File(data).listFiles()!!.first { File(it, "lib64").isDirectory }
    val icu = File("$data/icu").listFiles()!!.first { it.name.endsWith(".dat") }
    check(
        Bridge().init(
            props, File("$data/fonts"), "$natives/lib64", icu.path, "$data/hyphen-data",
            arrayOf("$data/keyboards/Generic.kcm"), mapOf(), log,
        ),
    ) { "layoutlib did not start" }
    Bridge.prepareThread()
    val metrics = DisplayMetrics().apply {
        density = 1f
        densityDpi = 160
        widthPixels = 400
        heightPixels = 800
    }
    val callback = object : LayoutlibCallback() {
        override fun createXmlParserForPsiFile(fileName: String) = throw UnsupportedOperationException()
        override fun createXmlParserForFile(fileName: String) = throw UnsupportedOperationException()
        override fun createXmlParser() = throw UnsupportedOperationException()
        override fun loadView(name: String, sig: Array<out Class<*>>?, args: Array<out Any>?): Any? = null
        override fun resolveResourceId(id: Int): ResourceReference? = null
        override fun getOrGenerateResourceId(ref: ResourceReference): Int = 0
        override fun getParser(value: ResourceValue): ILayoutPullParser? = null
        override fun getAdapterBinding(cookie: Any?, attrs: Map<String, String>): AdapterBinding? = null
        override fun getActionBarCallback() = ActionBarCallback()
    }
    val assets = object : AssetRepository() {
        override fun isSupported() = false
    }
    val context = BridgeContext(
        Any(), metrics, RenderResources(), assets, callback, android.content.res.Configuration(), 36, false,
    )
    context.initResources(assets)
    RenderAction::class.java.getDeclaredField("sCurrentContext").apply { isAccessible = true }.set(null, context)
    // The no-argument configuration holds Android's px defaults (touch slop 8);
    // the one views build reads them from resources there are none of here.
    val vc = ViewConfiguration::class.java
    val key = vc.getDeclaredMethod("createKey", Context::class.java).apply { isAccessible = true }.invoke(null, context) as Long
    @Suppress("UNCHECKED_CAST", "DEPRECATION")
    (vc.getDeclaredField("sConfigurations").apply { isAccessible = true }.get(null) as LongSparseArray<Any>)
        .put(key, ViewConfiguration())
    return context
}

// ---- Events ----------------------------------------------------------------

class P(val id: Int, val x: Float, val y: Float, val pressure: Float = 1f)

fun event(action: Int, time: Long, vararg points: P, offsetX: Float = 0f, offsetY: Float = 0f): MotionEvent {
    val props = Array(points.size) { i -> PointerProperties().apply { id = points[i].id; toolType = MotionEvent.TOOL_TYPE_FINGER } }
    val e = MotionEvent.obtain(0, time, action, points.size, props, coords(points, offsetX, offsetY), 0, 0, 1f, 1f, 3, 0, 0x1002, 0)
    e.offsetLocation(-offsetX, -offsetY)
    return e
}

fun coords(points: Array<out P>, offsetX: Float = 0f, offsetY: Float = 0f) =
    Array(points.size) { i -> PointerCoords().apply { x = points[i].x + offsetX; y = points[i].y + offsetY; pressure = points[i].pressure } }

fun pointerAction(action: Int, index: Int) = action or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)

// ---- Results ---------------------------------------------------------------

private var failures = 0

fun expect(what: String, actual: Any?, wanted: Any?) {
    if (actual == wanted) return
    failures++
    println("FAIL $what: got $actual, wanted $wanted")
}

/** Print the verdict the Rust test reads, and leave. */
fun finish(check: String) {
    println(if (failures == 0) "$check host check: ok" else "$check host check: $failures failed")
    System.exit(if (failures == 0) 0 else 1)
}
