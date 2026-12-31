package io.idealyst.runtime

import android.content.Context
import android.graphics.Canvas
import android.graphics.Typeface
import android.os.Build
import android.text.BoringLayout
import android.text.Layout
import android.text.Spanned
import android.text.StaticLayout
import android.text.TextDirectionHeuristics
import android.text.TextPaint
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.View
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityManager
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.TextView
import java.text.BreakIterator
import java.util.WeakHashMap
import kotlin.math.ceil

/**
 * The `text` primitive: a `View` that lays out and draws its own text.
 *
 * A `TextView` is Android's whole text widget (editing, selection,
 * autofill, autosize, movement methods), and its constructor resolves the
 * theme's text style and sets all of that up for every label: 45–100 µs a
 * label on an emulator, most of the cost of mounting a list. A label needs a
 * paint and a laid-out paragraph, which this view builds itself (~10 µs),
 * caching the [Layout] per width so the layout engine's measure probes are
 * lookups.
 *
 * It renders as the `TextView` it replaces, pixel for pixel:
 *
 *  - Theme defaults (text size, typeface, colour, locale, font features,
 *    line breaking, fallback line spacing) are copied from one real
 *    `TextView` per theme and font scale ([Defaults]), so an unstyled label
 *    matches what the theme would have drawn.
 *  - [onMeasure] follows `TextView.onMeasure`: width = min(available,
 *    unwrapped width + padding), height = the layout's height at that width
 *    plus padding, the paragraph capped at [setMaxLines].
 *  - [onDraw] follows `TextView.onDraw`: clipped to the padding box (grown
 *    by the shadow), offset vertically by the gravity.
 *
 * One difference from `TextView`, on purpose: a word too long for its line
 * stays whole and overflows the box's end edge, as on web (CSS
 * `overflow-wrap: normal`), iOS and macOS, where `StaticLayout` would split
 * it between characters ("ACTIV" / "E" in a narrow table header). The
 * paragraph is laid out at least as wide as its widest unbreakable run
 * ([widestRun]), and [layout] widens the view to that width.
 *  - The backend's `TextView` setup is the default: no font padding, line
 *    spacing 1.0, no minimum height, gravity `TOP | START`: a label taller
 *    than its text (stretched by `align-items: stretch`) draws from its top,
 *    as web, iOS and macOS do, and its padding is what moves the text in.
 *
 * The setters the backend calls on a text node keep `TextView`'s names and
 * signatures (`setTextColor(int)` is also what `ObjectAnimator`'s
 * `"textColor"` property resolves), so the style code, fonts, animation and
 * introspection reach a label the way they reach a `TextView`.
 *
 * Accessibility reports the text and the `TextView` class name, which is
 * what TalkBack and `uiautomator` read from a label. Like a `TextView`, a
 * label is important for accessibility from construction: Android leaves an
 * unimportant view out of the tree TalkBack gets, so the text would be
 * neither reachable nor read as part of the control around it.
 *
 * A styled text's link runs are [RustLinkSpan]s in its text. Once the
 * backend gives the label a [RustLinkListener] ([setLinkListener]), a touch
 * that begins and ends on the same link run activates it, the mouse pointer
 * is the hand over a link, and the rest of the label lets touches through
 * to what is beneath it, as before.
 */
class RustLabel(context: Context) : View(context), LinkActivator {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takes(this, ev) && super.dispatchTouchEvent(ev)

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean =
        RustPointerEvents.takesGeneric(this, ev) && super.dispatchGenericMotionEvent(ev)

    /** The paint every line is drawn with; spans layer over it. */
    val paint: TextPaint
    private var text: CharSequence = ""
    private var textColor: Int
    private var gravity = Gravity.TOP or Gravity.START
    private var maxLines = Int.MAX_VALUE
    private var ellipsize: TextUtils.TruncateAt? = null
    private var shadowRadius = 0f
    private var shadowDx = 0f
    private var shadowDy = 0f
    private val defaults: Defaults

    /** Where link activations go; `null` for a label without links. */
    private var linkListener: RustLinkListener? = null

    /** The link run a touch went down on, until it ends. */
    private var pressedLink: RustLinkSpan? = null

    /** The layout drawn, at the last width asked for. */
    private var layout: Layout? = null
    /** Recent layouts by content width, newest last. The layout engine
     *  asks a label for its size at two or three widths a pass (min- and
     *  max-content, then the final width), so one cached width rebuilt
     *  the paragraph on alternate probes. */
    private val layouts = ArrayList<Pair<Int, Layout>>(LAYOUT_CACHE)
    /** The unwrapped width of [text] in px, or -1 until measured. */
    private var desiredWidth = -1
    /** The widest run of [text] no line may break, in px, or -1 until
     *  measured. */
    private var widestRunPx = -1

    init {
        defaults = Defaults.of(context)
        // `set(TextPaint)`, not the `TextPaint(Paint)` constructor: that
        // copies only `Paint`'s fields and drops `density`, which a dip
        // `AbsoluteSizeSpan` scales by (a 20dp run drew at 20px).
        paint = TextPaint().apply { set(defaults.paint) }
        textColor = defaults.color
        paint.color = textColor
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
    }

    // --- The TextView surface the backend calls ---------------------------

    fun setText(t: CharSequence?) {
        val changed = !TextUtils.equals(text, t ?: "")
        text = t ?: ""
        textChanged()
        if (changed) notifyTextChanged()
    }

    /**
     * What `TextView.setText` tells accessibility: the node's text changed.
     * It is how TalkBack refreshes the text it holds for this node and how
     * a `live_region` label's new value gets announced.
     */
    private fun notifyTextChanged() {
        val am = context.getSystemService(Context.ACCESSIBILITY_SERVICE) as? AccessibilityManager
        if (am == null || !am.isEnabled || !isAttachedToWindow) return
        @Suppress("DEPRECATION")
        val event = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED)
        event.contentChangeTypes = AccessibilityEvent.CONTENT_CHANGE_TYPE_TEXT
        sendAccessibilityEventUnchecked(event)
    }

    fun getText(): CharSequence = text

    fun setTextColor(color: Int) {
        if (color == textColor) return
        textColor = color
        paint.color = color
        invalidate()
    }

    fun getCurrentTextColor(): Int = textColor

    fun setTextSize(unit: Int, size: Float) {
        val px = TypedValue.applyDimension(unit, size, resources.displayMetrics)
        if (px == paint.textSize) return
        paint.textSize = px
        textChanged()
    }

    fun getTextSize(): Float = paint.textSize

    /**
     * `TextView.setTypeface(Typeface, int)`: `style` asks for bold and/or
     * italic; whatever the face lacks is synthesized with fake bold and a
     * skew, exactly as `TextView` does.
     */
    fun setTypeface(tf: Typeface?, style: Int) {
        if (style > 0) {
            val face = if (tf == null) Typeface.defaultFromStyle(style) else Typeface.create(tf, style)
            setTypeface(face)
            val need = style and (face?.style ?: 0).inv()
            paint.isFakeBoldText = (need and Typeface.BOLD) != 0
            paint.textSkewX = if ((need and Typeface.ITALIC) != 0) -0.25f else 0f
        } else {
            paint.isFakeBoldText = false
            paint.textSkewX = 0f
            setTypeface(tf)
        }
        textChanged()
    }

    fun setTypeface(tf: Typeface?) {
        if (paint.typeface != tf) {
            paint.typeface = tf
            textChanged()
        }
    }

    fun getTypeface(): Typeface? = paint.typeface

    fun setGravity(g: Int) {
        var value = g
        if (value and Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK == 0) value = value or Gravity.START
        if (value and Gravity.VERTICAL_GRAVITY_MASK == 0) value = value or Gravity.TOP
        if (value == gravity) return
        val horizontalChanged = (value and Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK) !=
            (gravity and Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK)
        gravity = value
        if (horizontalChanged) {
            layout = null
            layouts.clear()
        }
        invalidate()
    }

    fun getGravity(): Int = gravity

    fun setMaxLines(lines: Int) {
        if (lines == maxLines) return
        maxLines = lines
        textChanged()
    }

    fun getMaxLines(): Int = maxLines

    fun setEllipsize(where: TextUtils.TruncateAt?) {
        if (where == ellipsize) return
        ellipsize = where
        textChanged()
    }

    fun setShadowLayer(radius: Float, dx: Float, dy: Float, color: Int) {
        paint.setShadowLayer(radius, dx, dy, color)
        shadowRadius = radius
        shadowDx = dx
        shadowDy = dy
        invalidate()
    }

    /** The laid-out paragraph as drawn, or null before the first measure. */
    fun getLayout(): Layout? = layout

    // --- Layout ------------------------------------------------------------

    private fun textChanged() {
        layout = null
        layouts.clear()
        desiredWidth = -1
        widestRunPx = -1
        requestLayout()
        invalidate()
    }

    private fun isRtl(): Boolean =
        TextDirectionHeuristics.FIRSTSTRONG_LTR.isRtl(text, 0, text.length)

    /** `TextView.getLayoutAlignment` for this gravity, with LEFT/RIGHT resolved
     *  against the paragraph direction (their `Layout.Alignment`s are hidden). */
    private fun alignment(): Layout.Alignment =
        when (gravity and Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK) {
            Gravity.START -> Layout.Alignment.ALIGN_NORMAL
            Gravity.END -> Layout.Alignment.ALIGN_OPPOSITE
            Gravity.LEFT -> if (isRtl()) Layout.Alignment.ALIGN_OPPOSITE else Layout.Alignment.ALIGN_NORMAL
            Gravity.RIGHT -> if (isRtl()) Layout.Alignment.ALIGN_NORMAL else Layout.Alignment.ALIGN_OPPOSITE
            Gravity.CENTER_HORIZONTAL -> Layout.Alignment.ALIGN_CENTER
            else -> Layout.Alignment.ALIGN_NORMAL
        }

    /** `TextView`'s boring check: on API 33+ with fallback line spacing (a
     *  fallback font can raise a single line too); below, the two-argument
     *  form, which is first-strong LTR. */
    private fun boring(): BoringLayout.Metrics? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            BoringLayout.isBoring(text, paint, TextDirectionHeuristics.FIRSTSTRONG_LTR, defaults.fallbackLineSpacing, null)
        } else {
            BoringLayout.isBoring(text, paint)
        }

    private fun boringLayout(
        w: Int,
        align: Layout.Alignment,
        b: BoringLayout.Metrics,
        ellipsizeAt: TextUtils.TruncateAt?,
    ): BoringLayout =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            BoringLayout.make(text, paint, w, align, b, false, ellipsizeAt, w, defaults.fallbackLineSpacing)
        } else if (ellipsizeAt != null) {
            BoringLayout.make(text, paint, w, align, 1f, 0f, b, false, ellipsizeAt, w)
        } else {
            BoringLayout.make(text, paint, w, align, 1f, 0f, b, false)
        }

    /** The unwrapped width of the text, as `TextView.onMeasure` computes it. */
    private fun desiredWidth(): Int {
        if (desiredWidth < 0) {
            val b = boring()
            desiredWidth = b?.width ?: ceil(Layout.getDesiredWidth(text, paint)).toInt()
        }
        return desiredWidth
    }

    /**
     * The width of the widest run of [text] that no line may break, in px:
     * the text between two line-break opportunities (spaces, after a
     * hyphen, between CJK ideographs, as `BreakIterator.getLineInstance`
     * finds them), without the space that ends it. Not a split on
     * whitespace: a Chinese sentence has none, and would never wrap.
     *
     * 0 for a label with a line limit: that one truncates in its box, where
     * web clips it too.
     */
    private fun widestRun(): Int {
        if (maxLines != Int.MAX_VALUE || ellipsize != null) return 0
        if (widestRunPx < 0) widestRunPx = measureWidestRun()
        return widestRunPx
    }

    private fun measureWidestRun(): Int {
        if (text.isEmpty()) return 0
        val breaks = BreakIterator.getLineInstance()
        breaks.setText(text.toString())
        var widest = 0f
        var start = breaks.first()
        var end = breaks.next()
        while (end != BreakIterator.DONE) {
            var last = end
            while (last > start && isBreakingSpace(text[last - 1])) last--
            if (last > start) widest = maxOf(widest, Layout.getDesiredWidth(text, start, last, paint))
            start = end
            end = breaks.next()
        }
        return ceil(widest).toInt()
    }

    /** A space a line may break after; a no-break space joins its words. */
    private fun isBreakingSpace(c: Char): Boolean =
        Character.isWhitespace(c) && c != '\u00A0' && c != '\u2007' && c != '\u202F'

    /** How far the widest run reaches past a box [boxWidth] px wide. */
    private fun overflowPast(boxWidth: Int): Int =
        maxOf(0, widestRun() - (boxWidth - paddingLeft - paddingRight))

    /**
     * Layout's box, widened at its end edge (right, or left for
     * right-to-left text) when a word is wider than it: the word draws
     * whole and overflows, as on web. Not drawn past the bounds instead:
     * the parent clips a child to the child's bounds unless the author
     * declares `overflow: visible` on it. A background on such a label
     * covers the widened box, where web's covers the box alone.
     */
    override fun layout(l: Int, t: Int, r: Int, b: Int) {
        val extra = overflowPast(r - l)
        when {
            extra == 0 -> super.layout(l, t, r, b)
            isRtl() -> super.layout(l - extra, t, r, b)
            else -> super.layout(l, t, r + extra, b)
        }
    }

    /** The layout at content width [width] (at least the widest run, so no
     *  word breaks), built once per width. */
    private fun layoutFor(width: Int): Layout {
        val w = maxOf(width, widestRun(), 0)
        for (i in layouts.indices) {
            if (layouts[i].first == w) {
                layout = layouts[i].second
                return layouts[i].second
            }
        }
        val b = boring()
        val align = alignment()
        // TextView keeps a boring (single-direction, single-line) paragraph
        // that fits, or that it ellipsizes onto one line, in a BoringLayout.
        val l = if (b != null && b.width <= w && maxLines >= 1) {
            boringLayout(w, align, b, null)
        } else if (b != null && maxLines == 1 && ellipsize != null) {
            boringLayout(w, align, b, ellipsize)
        } else {
            val builder = StaticLayout.Builder.obtain(text, 0, text.length, paint, w)
                .setAlignment(align)
                .setTextDirection(TextDirectionHeuristics.FIRSTSTRONG_LTR)
                .setIncludePad(false)
                .setLineSpacing(0f, 1f)
                .setBreakStrategy(defaults.breakStrategy)
                .setHyphenationFrequency(defaults.hyphenationFrequency)
                .setJustificationMode(defaults.justificationMode)
                .setMaxLines(maxLines)
            if (ellipsize != null) builder.setEllipsize(ellipsize).setEllipsizedWidth(w)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                builder.setUseLineSpacingFromFallbacks(defaults.fallbackLineSpacing)
            }
            builder.build()
        }
        if (layouts.size == LAYOUT_CACHE) layouts.removeAt(0)
        layouts.add(w to l)
        layout = l
        return l
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val size = measureSize(widthMeasureSpec, heightMeasureSpec)
        setMeasuredDimension((size ushr 32).toInt(), size.toInt())
    }

    /**
     * The size [onMeasure] gives for these specs, packed `width << 32 |
     * height`, without measuring the view: the layout engine's probe. It
     * changes no view state, so unlike `View.measure` on a `TextView` there
     * is nothing to put back afterwards, and it skips `View.measure`'s own
     * cache and bookkeeping, which cost more than the answer.
     */
    fun measureSize(widthMeasureSpec: Int, heightMeasureSpec: Int): Long {
        val wMode = MeasureSpec.getMode(widthMeasureSpec)
        val wSize = MeasureSpec.getSize(widthMeasureSpec)
        val hMode = MeasureSpec.getMode(heightMeasureSpec)
        val hSize = MeasureSpec.getSize(heightMeasureSpec)
        val padH = paddingLeft + paddingRight
        val padV = paddingTop + paddingBottom
        var width = if (wMode == MeasureSpec.EXACTLY) {
            wSize
        } else {
            val w = maxOf(desiredWidth() + padH, suggestedMinimumWidth)
            // A word wider than the space offered is reported whole, past it.
            maxOf(if (wMode == MeasureSpec.AT_MOST) minOf(w, wSize) else w, widestRun() + padH)
        }
        width = maxOf(width, 0)
        val l = layoutFor(width - padH)
        // `TextView.getDesiredHeight`: a line limit without ellipsis keeps
        // every line in the layout (StaticLayout only drops lines it
        // ellipsizes) and caps the height at the limit; the rest is clipped.
        val lines = minOf(l.lineCount, maxLines)
        var height = maxOf(l.getLineTop(lines) + padV, suggestedMinimumHeight)
        if (hMode == MeasureSpec.EXACTLY) height = hSize
        else if (hMode == MeasureSpec.AT_MOST) height = minOf(height, hSize)
        return (width.toLong() shl 32) or (height.toLong() and 0xffffffffL)
    }

    /** `TextView.getVerticalOffset`: where the paragraph sits in a taller box. */
    private fun verticalOffset(l: Layout): Int {
        val box = height - paddingTop - paddingBottom
        val textHeight = l.height
        if (textHeight >= box) return 0
        return when (gravity and Gravity.VERTICAL_GRAVITY_MASK) {
            Gravity.CENTER_VERTICAL -> (box - textHeight) shr 1
            Gravity.BOTTOM -> box - textHeight
            else -> 0
        }
    }

    override fun onDraw(canvas: Canvas) {
        val l = layoutFor(width - paddingLeft - paddingRight)
        canvas.save()
        // TextView clips to the padding box, grown by any shadow.
        val r = shadowRadius
        canvas.clipRect(
            paddingLeft + minOf(0f, shadowDx - r),
            paddingTop + minOf(0f, shadowDy - r),
            width - paddingRight + maxOf(0f, shadowDx + r),
            height - paddingBottom + maxOf(0f, shadowDy + r),
        )
        canvas.translate(paddingLeft.toFloat(), (paddingTop + verticalOffset(l)).toFloat())
        l.draw(canvas)
        canvas.restore()
    }

    // --- Links -------------------------------------------------------------

    override fun setLinkListener(listener: RustLinkListener) {
        linkListener = listener
    }

    /** Activate the link run with [target] (a tap, or TalkBack's links menu). */
    override fun activateLink(target: String) {
        linkListener?.activate(target)
    }

    /**
     * The link run whose glyph is under ([x], [y]) (view coordinates), or
     * `null`: the paragraph sits at the padding plus [verticalOffset], as
     * [onDraw] places it, and only a glyph counts, not the space past a
     * line's end.
     */
    private fun linkAt(x: Float, y: Float): RustLinkSpan? {
        val spanned = text as? Spanned ?: return null
        val l = layout ?: return null
        val lx = x - paddingLeft
        val ly = y - paddingTop - verticalOffset(l)
        if (ly < 0 || ly >= l.height) return null
        val line = l.getLineForVertical(ly.toInt())
        if (lx < l.getLineLeft(line) || lx >= l.getLineRight(line)) return null
        // The nearest character boundary; the character under x is the one
        // before it when the boundary is right of x.
        var at = l.getOffsetForHorizontal(line, lx)
        if (at > l.getLineStart(line) && l.getPrimaryHorizontal(at) > lx) at -= 1
        return spanned.getSpans(at, at + 1, RustLinkSpan::class.java).firstOrNull {
            spanned.getSpanStart(it) <= at && at < spanned.getSpanEnd(it)
        }
    }

    override fun hasLinkAt(x: Float, y: Float): Boolean = linkAt(x, y) != null

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (linkListener == null) return super.onTouchEvent(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                pressedLink = linkAt(event.x, event.y)
                if (pressedLink != null) return true
            }
            MotionEvent.ACTION_MOVE -> if (pressedLink != null) return true
            MotionEvent.ACTION_UP -> {
                val pressed = pressedLink
                pressedLink = null
                if (pressed != null) {
                    if (linkAt(event.x, event.y) === pressed) activateLink(pressed.target)
                    return true
                }
            }
            MotionEvent.ACTION_CANCEL -> pressedLink = null
        }
        return super.onTouchEvent(event)
    }

    override fun onResolvePointerIcon(event: MotionEvent, pointerIndex: Int): PointerIcon? {
        if (linkListener != null && linkAt(event.getX(pointerIndex), event.getY(pointerIndex)) != null) {
            return PointerIcon.getSystemIcon(context, PointerIcon.TYPE_HAND)
        }
        return super.onResolvePointerIcon(event, pointerIndex)
    }

    // --- Accessibility -----------------------------------------------------

    override fun getAccessibilityClassName(): CharSequence = TextView::class.java.name

    /**
     * Not in the tree under a named element: its name replaces its text
     * (`docs/accessibility.md`), as VoiceOver treats a labelled view. The
     * backend writes such a name as a `contentDescription` with importance
     * YES (`a11y_policy`); a description alone is only a state ("busy"), and
     * a named dialog or landmark has a pane title, so both keep their text.
     */
    override fun isImportantForAccessibility(): Boolean =
        super.isImportantForAccessibility() && !inNamedElement()

    private fun inNamedElement(): Boolean {
        var ancestor = parent
        while (ancestor is View) {
            if (ancestor.contentDescription != null &&
                ancestor.importantForAccessibility == IMPORTANT_FOR_ACCESSIBILITY_YES
            ) {
                return true
            }
            // An unnamed control is named by the text in it, wherever it is.
            if (ancestor.isClickable) return false
            ancestor = ancestor.parent
        }
        return false
    }

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.text = text
    }

    override fun onPopulateAccessibilityEvent(event: AccessibilityEvent) {
        super.onPopulateAccessibilityEvent(event)
        if (text.isNotEmpty()) event.text.add(text)
    }

    private companion object {
        const val LAYOUT_CACHE = 3
    }

    /**
     * What a label inherits from the theme, read once from a real
     * `TextView` for each theme and font scale. Copying them is what makes
     * an unstyled label match the `TextView` it replaces, except its size:
     * an unstyled label draws at `RustViewFactory.UNSTYLED_TEXT_DP` in dp,
     * which the framework scales for the OS text size.
     */
    private class Defaults(
        val paint: TextPaint,
        val color: Int,
        val breakStrategy: Int,
        val hyphenationFrequency: Int,
        val justificationMode: Int,
        val fallbackLineSpacing: Boolean,
        val fontScale: Float,
    ) {
        companion object {
            private val byTheme = WeakHashMap<Any, Defaults>()

            fun of(context: Context): Defaults {
                val key: Any = context.theme ?: context
                val scale = context.resources.configuration.fontScale
                byTheme[key]?.let { if (it.fontScale == scale) return it }
                val tv = TextView(context)
                val d = Defaults(
                    // The theme's face, at the framework's unstyled size in
                    // dp (see `RustViewFactory.UNSTYLED_TEXT_DP`).
                    paint = TextPaint().apply {
                        set(tv.paint)
                        textSize = TypedValue.applyDimension(
                            TypedValue.COMPLEX_UNIT_DIP,
                            RustViewFactory.UNSTYLED_TEXT_DP,
                            context.resources.displayMetrics,
                        )
                    },
                    color = tv.currentTextColor,
                    breakStrategy = tv.breakStrategy,
                    hyphenationFrequency = tv.hyphenationFrequency,
                    justificationMode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) tv.justificationMode else 0,
                    fallbackLineSpacing = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) tv.isFallbackLineSpacing else false,
                    fontScale = scale,
                )
                byTheme[key] = d
                return d
            }
        }
    }
}
