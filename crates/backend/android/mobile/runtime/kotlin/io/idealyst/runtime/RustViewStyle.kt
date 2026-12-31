package io.idealyst.runtime

import android.graphics.Outline
import android.view.View
import android.view.ViewGroup
import android.view.ViewOutlineProvider
import android.widget.HorizontalScrollView
import android.widget.ScrollView
import androidx.recyclerview.widget.RecyclerView

/**
 * View setters every style pass writes, in one JNI call.
 */
object RustViewStyle {
    /**
     * The scroll-surface properties (`overscroll_behavior`, `scrollbar`).
     * Written on every pass, on every view, so a reactive flip back to
     * `Auto` restores the default; a view that does not scroll ignores
     * them. Three setters from Rust were three by-name JNI calls per
     * styled view.
     *
     * [contains] (`contain` and `none`) keeps a drag past the scroller's edge
     * from the scrollers around it ([RustNestedScroll]). A `RecyclerView`
     * also passes drags on by itself, through nested scrolling.
     */
    @JvmStatic
    fun scrollSurface(view: View, overScrollMode: Int, showScrollBars: Boolean, contains: Boolean) {
        view.overScrollMode = overScrollMode
        view.isHorizontalScrollBarEnabled = showScrollBars
        view.isVerticalScrollBarEnabled = showScrollBars
        if (view is RustScroller) view.nestedScroll.contains = contains
        if (view is RustRecyclerView) view.isNestedScrollingEnabled = !contains
    }

    /** [contentClip] modes, matching `overflow_clip_policy::ContentClip`. */
    const val CLIP_OFF = 0
    const val CLIP_ON = 1
    const val CLIP_DEFAULT = 2

    /**
     * Whether `view` clips its own content and descendants to its (possibly
     * rounded) outline: `overflow: hidden`, as on iOS and web.
     *
     * Android's own knob, `ViewGroup.clipChildren`, is set on a PARENT and
     * clips each child to that child's bounds, so it cannot say "this view
     * clips what it holds". Every container the backend builds turns it off
     * ([unclipped]) and clips with `clipToOutline` on the view itself.
     *
     * [CLIP_DEFAULT] is what the view does with no `overflow` stated:
     * scrollers clip to their viewport ([clipsByDefault]), anything else
     * does not.
     */
    @JvmStatic
    fun contentClip(view: View, mode: Int) {
        val clip = when (mode) {
            CLIP_ON -> true
            CLIP_OFF -> false
            else -> clipsByDefault(view)
        }
        if (clip && view.outlineProvider === ViewOutlineProvider.BACKGROUND) {
            view.outlineProvider = RustContentClipOutline
        }
        view.clipToOutline = clip
    }

    /** A scroller cuts its content at its viewport with no `overflow`
     *  stated, as a web `overflow: auto` box and a `UIScrollView` do. */
    @JvmStatic
    fun clipsByDefault(view: View): Boolean =
        view is ScrollView ||
            view is HorizontalScrollView ||
            view is RecyclerView ||
            view is RustTwoAxisScrollView ||
            view is RustVirtualGrid

    /**
     * A container that lets every child draw past its own bounds and past
     * this container's padding: the iOS and web default. Whether anything is
     * cut is then up to the view that states `overflow: hidden`
     * ([contentClip]).
     */
    @JvmStatic
    fun unclipped(group: ViewGroup) {
        group.clipChildren = false
        group.clipToPadding = false
    }
}

/**
 * The outline a clipping view cuts to: its background's (a rounded
 * `GradientDrawable` gives the rounded rect), else its bounds. Android's
 * default `BACKGROUND` provider leaves an empty outline for a background that
 * has none of its own (a `RippleDrawable` with no mask), and an empty outline
 * clips nothing. The bounds fallback has alpha 0, as `BACKGROUND`'s
 * no-background rect does, so it casts no elevation shadow.
 */
object RustContentClipOutline : ViewOutlineProvider() {
    override fun getOutline(view: View, outline: Outline) {
        view.background?.getOutline(outline)
        if (outline.isEmpty) {
            outline.setRect(0, 0, view.width, view.height)
            outline.alpha = 0f
        }
    }
}
