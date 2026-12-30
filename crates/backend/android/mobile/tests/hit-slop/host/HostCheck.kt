// Runs the event half of RustHitSlop.kt on this machine: real `MotionEvent`s
// and Android's own `ViewGroup` / `View.onTouchEvent`, from the layoutlib
// that ships with Android Studio (run-host.sh). The arithmetic is also
// stated and tested in Rust (`hit_slop_policy.rs`, `shift_model`); this
// checks the Kotlin that applies it to events, which that test can't reach.
//
// Not covered: `nativeResolve` (JNI, tested in Rust over a fake tree) and
// `candidates` (needs views attached to a window). The remap a resolution
// would answer is put in place by hand.

package io.idealyst.runtime

import android.content.Context
import android.util.DisplayMetrics
import android.util.LongSparseArray
import android.view.MotionEvent
import android.view.MotionEvent.PointerCoords
import android.view.MotionEvent.PointerProperties
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.Window
import android.widget.FrameLayout
import android.widget.ScrollView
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
private const val TOUCH_SLOP = 8f

private fun startLayoutlib(data: String): Context {
    val log = Proxy.newProxyInstance(ILayoutLog::class.java.classLoader, arrayOf(ILayoutLog::class.java)) { _, m, args ->
        if (m.name == "error") {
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

// ---- RustHitSlop's private parts ----------------------------------------

private val shifts = RustHitSlop::class.java.getDeclaredField("shifts").apply { isAccessible = true }.get(null) as PointerShifts
private val rebuildMethod =
    RustHitSlop::class.java.getDeclaredMethod("rebuild", MotionEvent::class.java).apply { isAccessible = true }

private fun rebuild(e: MotionEvent) = rebuildMethod.invoke(RustHitSlop, e) as MotionEvent

/** The remap of a press at ([x], [y]) on a [size] px box at ([left], [top])
 *  with a 44 px tap area. */
private fun shiftFor(x: Float, y: Float, left: Float, top: Float, size: Float = 28f, freeY: Boolean = false): PointerShift {
    val reach = (44f - size) / 2
    val inset = size / 4
    val px = x.coerceIn(left + inset, left + size - inset)
    val py = y.coerceIn(top + inset, top + size - inset)
    return PointerShift(
        px - x, py - y,
        left - reach, top - reach, left + size + reach, top + size + reach,
        left, top, left + size, top + size,
        false, freeY, TOUCH_SLOP,
    )
}

// ---- Events ----------------------------------------------------------------

private class P(val id: Int, val x: Float, val y: Float, val pressure: Float = 1f)

private fun event(action: Int, time: Long, vararg points: P, offsetX: Float = 0f, offsetY: Float = 0f): MotionEvent {
    val props = Array(points.size) { i -> PointerProperties().apply { id = points[i].id; toolType = MotionEvent.TOOL_TYPE_FINGER } }
    val e = MotionEvent.obtain(0, time, action, points.size, props, coords(points, offsetX, offsetY), 0, 0, 1f, 1f, 3, 0, 0x1002, 0)
    e.offsetLocation(-offsetX, -offsetY)
    return e
}

private fun coords(points: Array<out P>, offsetX: Float = 0f, offsetY: Float = 0f) =
    Array(points.size) { i -> PointerCoords().apply { x = points[i].x + offsetX; y = points[i].y + offsetY; pressure = points[i].pressure } }

private fun pointerAction(action: Int, index: Int) = action or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)

/** The window's views, and nothing else a callback has. */
private fun windowOver(root: View): Window.Callback =
    Proxy.newProxyInstance(Window.Callback::class.java.classLoader, arrayOf(Window.Callback::class.java)) { _, m, args ->
        if (m.name == "dispatchTouchEvent") root.dispatchTouchEvent(args[0] as MotionEvent) else null
    } as Window.Callback

/** What RustActivityWindowCallback does with an event, [onDown] standing for
 *  the resolution. Without it a view in slop is only a remap away. */
private class Gesture(private val root: View) {
    private val views = windowOver(root)

    fun send(e: MotionEvent, onDown: PointerShift? = null) {
        val down = e.actionMasked == MotionEvent.ACTION_DOWN
        if (down) shifts.clear()
        if (onDown != null) shifts.put(e.getPointerId(e.actionIndex), onDown)
        val routed = if (shifts.isEmpty()) e else rebuild(e)
        try {
            RustHitSlop.dispatch(routed, views)
        } finally {
            RustHitSlop.finish(e, routed)
        }
    }
}

// ---- Checks -------------------------------------------------------------------

private var failures = 0

private fun expect(what: String, actual: Any?, wanted: Any?) {
    if (actual == wanted) return
    failures++
    println("FAIL $what: got $actual, wanted $wanted")
}

private class Button(context: Context) : FrameLayout(context) {
    var clicks = 0

    init {
        isClickable = true
    }

    override fun performClick(): Boolean {
        clicks++
        return true
    }

    /** A release posts its click; a view in no window would only queue it. */
    override fun post(action: Runnable): Boolean {
        action.run()
        return true
    }
}

/** A window of 400 x 800 with a 28 px button at (100, 100). */
private class Screen(val context: Context) {
    val root = FrameLayout(context).apply { layout(0, 0, 400, 800) }
    val button = Button(context)
    val gesture = Gesture(root)

    init {
        root.addView(button)
        button.layout(100, 100, 128, 128)
    }
}

private fun aRebuiltDownIsAtTheProbePoint() {
    shifts.clear()
    shifts.put(5, shiftFor(114f, 134f, 100f, 100f))
    val e = event(MotionEvent.ACTION_DOWN, 10, P(5, 114f, 134f, 0.4f), offsetX = 30f, offsetY = 60f)
    val r = rebuild(e)
    expect("mapped x, y", r.x to r.y, 114f to 121f)
    expect("raw follows by the window's offset (split screen)", r.rawX to r.rawY, 144f to 181f)
    expect("the original keeps its position", e.x to e.y, 114f to 134f)
    expect("pointer id", r.getPointerId(0), 5)
    expect("pressure", r.pressure, 0.4f)
    expect("times", r.downTime to r.eventTime, 0L to 10L)
    expect("device, source", r.deviceId to r.source, 3 to 0x1002)
    r.recycle()
    shifts.clear()
}

private fun historyIsRemappedSampleBySample() {
    shifts.clear()
    shifts.put(0, shiftFor(114f, 134f, 100f, 100f))
    val e = event(MotionEvent.ACTION_MOVE, 10, P(0, 114f, 134f))
    e.addBatch(20, coords(arrayOf(P(0, 114f, 132f))), 0)
    e.addBatch(30, coords(arrayOf(P(0, 116f, 130f))), 0)
    val r = rebuild(e)
    expect("history size", r.historySize, 2)
    expect("first sample", r.getHistoricalY(0, 0), 121f)
    expect("second sample", r.getHistoricalY(0, 1), 119f)
    expect("current sample", r.x to r.y, 116f to 117f)
    expect("sample times", listOf(r.getHistoricalEventTime(0), r.getHistoricalEventTime(1), r.eventTime), listOf(10L, 20L, 30L))
    r.recycle()
    shifts.clear()
}

private fun aNearMissPressesTheButtonAndFiresOnce(context: Context) {
    val s = Screen(context)
    s.gesture.send(event(MotionEvent.ACTION_DOWN, 0, P(0, 114f, 134f)), shiftFor(114f, 134f, 100f, 100f))
    expect("pressed at the down", s.button.isPressed, true)
    // Across the control to the far corner of the tap area, and back.
    var t = 1L
    for (p in listOf(114f to 128f, 114f to 110f, 96f to 93f, 135f to 93f, 135f to 135f)) {
        s.gesture.send(event(MotionEvent.ACTION_MOVE, t++, P(0, p.first, p.second)))
        expect("pressed at $p, in the tap area", s.button.isPressed, true)
    }
    s.gesture.send(event(MotionEvent.ACTION_UP, t, P(0, 135f, 135f)))
    expect("one click", s.button.clicks, 1)
    expect("no remap is left", shifts.isEmpty(), true)
}

private fun leavingTheTapAreaEndsThePress(context: Context) {
    for (p in listOf(114f to 137f, 114f to 91f, 91f to 114f, 137f to 114f)) {
        val s = Screen(context)
        s.gesture.send(event(MotionEvent.ACTION_DOWN, 0, P(0, 114f, 134f)), shiftFor(114f, 134f, 100f, 100f))
        s.gesture.send(event(MotionEvent.ACTION_MOVE, 1, P(0, p.first, p.second)))
        expect("not pressed at $p, 1 px past the tap area", s.button.isPressed, false)
        s.gesture.send(event(MotionEvent.ACTION_UP, 2, P(0, p.first, p.second)))
        expect("no click at $p", s.button.clicks, 0)
    }
}

private fun twoFingersPressTwoButtons(context: Context) {
    val s = Screen(context)
    val other = Button(context)
    s.root.addView(other)
    other.layout(100, 300, 128, 328)
    s.gesture.send(event(MotionEvent.ACTION_DOWN, 0, P(4, 114f, 134f)), shiftFor(114f, 134f, 100f, 100f))
    s.gesture.send(
        event(pointerAction(MotionEvent.ACTION_POINTER_DOWN, 1), 1, P(4, 114f, 134f), P(7, 114f, 334f)),
        shiftFor(114f, 334f, 100f, 300f),
    )
    expect("both pressed", s.button.isPressed to other.isPressed, true to true)
    s.gesture.send(event(pointerAction(MotionEvent.ACTION_POINTER_UP, 0), 2, P(4, 114f, 134f), P(7, 114f, 334f)))
    expect("the first fires, the second is still down", s.button.clicks to other.isPressed, 1 to true)
    expect("the first pointer's remap is gone", shifts.get(4) to (shifts.get(7) != null), null to true)
    s.gesture.send(event(MotionEvent.ACTION_UP, 3, P(7, 114f, 334f)))
    expect("the second fires", s.button.clicks to other.clicks, 1 to 1)
}

private fun aSecondFingerElsewhereIsNotMoved() {
    shifts.clear()
    shifts.put(4, shiftFor(114f, 134f, 100f, 100f))
    val r = rebuild(event(MotionEvent.ACTION_MOVE, 0, P(4, 114f, 134f), P(7, 250f, 260f)))
    expect("the slop finger", r.getX(0) to r.getY(0), 114f to 121f)
    expect("the other finger", r.getX(1) to r.getY(1), 250f to 260f)
    r.recycle()
    shifts.clear()
}

/** UC-5: a list takes a swipe that starts in slop as it takes one on the
 *  box: it starts after the same travel, follows the finger as far, and the
 *  button does not fire. */
private fun aSwipeFromSlopScrolls(context: Context) {
    /** The list's position after each px of a 60 px swipe up. */
    fun swipe(startY: Float, remap: Boolean): List<Int> {
        val root = FrameLayout(context).apply { layout(0, 0, 400, 800) }
        val scroller = ScrollView(context)
        val content = FrameLayout(context)
        val button = Button(context)
        content.addView(button)
        scroller.addView(content)
        root.addView(scroller)
        scroller.layout(0, 0, 400, 800)
        content.layout(0, 0, 400, 3000)
        button.layout(100, 100, 128, 128)
        val g = Gesture(root)
        g.send(event(MotionEvent.ACTION_DOWN, 0, P(0, 114f, startY)), if (remap) shiftFor(114f, startY, 100f, 100f, freeY = true) else null)
        val positions = (1..60).map { travel ->
            g.send(event(MotionEvent.ACTION_MOVE, travel * 10L, P(0, 114f, startY - travel)))
            scroller.scrollY
        }
        g.send(event(MotionEvent.ACTION_CANCEL, 1000, P(0, 114f, startY - 60)))
        expect("no click from a swipe at $startY", button.clicks, 0)
        return positions
    }
    val onBox = swipe(114f, false)
    expect("the list scrolls from the box", onBox.last() > 40, true)
    expect("the list's positions for a swipe from slop", swipe(134f, true), onBox)
}

/** What `on_touch` hears: the finger's own position, in the view's space. */
private fun theDeltaBackIsInTheViewsSpace(context: Context) {
    val root = FrameLayout(context).apply { layout(0, 0, 400, 800) }
    val scaled = FrameLayout(context).apply {
        pivotX = 0f
        pivotY = 0f
        scaleX = 2f
        scaleY = 2f
    }
    val heard = ArrayList<Pair<Float, Float>>()
    val view = View(context)
    view.setOnTouchListener { v, e ->
        val d = FloatArray(2)
        expect("a delta for the remapped pointer", RustHitSlop.localDelta(v, e.getPointerId(0), d), true)
        heard.add(e.x + d[0] to e.y + d[1])
        true
    }
    root.addView(scaled)
    scaled.addView(view)
    scaled.layout(100, 100, 300, 300)
    // On screen: a 28 px box at (100, 100).
    view.layout(0, 0, 14, 14)
    Gesture(root).send(event(MotionEvent.ACTION_DOWN, 0, P(0, 114f, 134f)), shiftFor(114f, 134f, 100f, 100f))
    expect("the finger, in the scaled view's own px", heard, listOf(7f to 17f))
    expect("no delta outside a dispatch", RustHitSlop.localDelta(view, 0, FloatArray(2)), false)
    shifts.clear()
}

/** The walk picks the same view as Android's own dispatch, with stacking by
 *  `View.z`, scrolled and scaled parents. */
private fun theWalkAgreesWithAndroidsDispatch(context: Context) {
    val decorField = RustHitSlop::class.java.getDeclaredField("decor").apply { isAccessible = true }
    val handlesField = RustHitSlop::class.java.getDeclaredField("handles").apply { isAccessible = true }
    val random = java.util.Random(3956)
    var owned = 0
    for (round in 0 until 2000) {
        var taken: View? = null
        val root = FrameLayout(context).apply { layout(0, 0, 400, 400) }
        fun fill(parent: ViewGroup, depth: Int) {
            for (i in 0 until 3) {
                val v = FrameLayout(context)
                if (random.nextInt(3) == 0) {
                    v.isClickable = true
                    v.setOnTouchListener { w, _ -> taken = w; true }
                }
                if (random.nextInt(8) == 0) v.visibility = View.INVISIBLE
                if (random.nextInt(3) == 0) v.translationZ = random.nextInt(3).toFloat()
                if (random.nextInt(4) == 0) v.scaleX = 0.5f + random.nextInt(3) / 2f
                if (random.nextInt(4) == 0) v.rotation = random.nextInt(90).toFloat()
                parent.addView(v)
                val l = random.nextInt(200)
                val t = random.nextInt(200)
                v.layout(l, t, l + 60 + random.nextInt(200), t + 60 + random.nextInt(200))
                if (random.nextInt(4) == 0) v.scrollTo(random.nextInt(40), random.nextInt(40))
                if (depth < 2) fill(v, depth + 1)
            }
        }
        fill(root, 0)
        val x = random.nextInt(400).toFloat()
        val y = random.nextInt(400).toFloat()
        root.dispatchTouchEvent(event(MotionEvent.ACTION_DOWN, 0, P(0, x, y)))
        decorField.set(null, root)
        val walk = RustHitSlop.walk(x, y).toList().chunked(4)
        @Suppress("UNCHECKED_CAST")
        val handles = handlesField.get(null) as ArrayList<View>
        // The owner `hit_from_walk` picks: the first owner to finish, children
        // before their parent.
        var picked: View? = null
        val open = ArrayList<List<Int>>()
        fun close(e: List<Int>) {
            if (picked == null && e[2] and RustHitSlop.CLICKABLE != 0) picked = handles[e[0]]
        }
        for (e in walk) {
            while (open.isNotEmpty() && open.last()[1] >= e[1]) close(open.removeAt(open.size - 1))
            open.add(e)
        }
        while (open.isNotEmpty()) close(open.removeAt(open.size - 1))
        if (picked !== taken) expect("round $round at ($x, $y): the walk's owner is the view that took the touch", false, true)
        if (taken != null) owned++
        handles.clear()
        (RustHitSlop::class.java.getDeclaredField("handleOf").apply { isAccessible = true }.get(null) as MutableMap<*, *>).clear()
        decorField.set(null, null)
    }
    expect("enough rounds hit an owner to mean something", owned > 200, true)
}

fun main(args: Array<String>) {
    val context = startLayoutlib(args[0])
    aRebuiltDownIsAtTheProbePoint()
    historyIsRemappedSampleBySample()
    aNearMissPressesTheButtonAndFiresOnce(context)
    leavingTheTapAreaEndsThePress(context)
    twoFingersPressTwoButtons(context)
    aSecondFingerElsewhereIsNotMoved()
    aSwipeFromSlopScrolls(context)
    theDeltaBackIsInTheViewsSpace(context)
    theWalkAgreesWithAndroidsDispatch(context)
    println(if (failures == 0) "hit-slop host check: ok" else "hit-slop host check: $failures failed")
    System.exit(if (failures == 0) 0 else 1)
}
