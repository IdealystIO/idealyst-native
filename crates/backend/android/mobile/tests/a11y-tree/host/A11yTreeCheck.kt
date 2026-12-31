// What TalkBack can reach and what it says there, over the accessibility tree
// Android builds from the runtime's own views (the layoutlib Android Studio
// ships, run-host.sh). #4395: a DrillSheet's push rows were skipped, because
// their text was not in that tree.
//
// The tree is Android's (`addChildrenForAccessibility`); which of its nodes
// take focus is TalkBack's rule, modelled in `stops`. What only a device shows
// (TalkBack itself, the JNI writes) is not covered. `a11y_policy` holds the
// values the backend writes to these views.

package io.idealyst.runtime

import android.content.Context
import android.view.AttachInfo_Accessor
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.FrameLayout
import android.widget.ImageView

/** The nodes TalkBack is given under [this]: Android leaves out a view that
 *  is not important for accessibility and puts its children in its place. */
private fun View.nodes(): List<View> = ArrayList<View>().also { addChildrenForAccessibility(it) }

/** What a node says itself: its description, else its text. */
private fun View.own(): String =
    (contentDescription ?: (this as? RustLabel)?.getText() ?: "").toString()

/** What TalkBack reads on a node: its own words, else those of the nodes in
 *  it that are not controls. */
private fun View.spoken(): String = own().ifEmpty {
    nodes().filterNot { it.isClickable }.map { it.spoken() }.filter { it.isNotEmpty() }.joinToString(", ")
}

/**
 * The stops of a swipe through [root], by what each says. A control is a stop
 * when it holds no nodes or has something to say; one that holds only silent
 * nodes is skipped. Anything else is a stop when it speaks and no control
 * around it does.
 */
private fun stops(root: View, inControl: Boolean = false): List<String> = root.nodes().flatMap {
    val stop = if (it.isClickable) it.nodes().isEmpty() || it.spoken().isNotEmpty() else !inControl && it.own().isNotEmpty()
    (if (stop) listOf(it.spoken()) else emptyList()) + stops(it, inControl || it.isClickable)
}

private class Screen(val context: Context) {
    /** In a window: Android builds the tree of attached views only. */
    val root = FrameLayout(context).also { AttachInfo_Accessor.setAttachInfo(it) }

    fun stops(): List<String> {
        arrange(root, 0)
        return stops(root)
    }

    /** One under another, in the order added: Android sorts the tree by
     *  position. A parent before its children, since a `FrameLayout` places
     *  them itself when it is laid out. */
    private fun arrange(view: View, top: Int) {
        view.layout(0, top, 200, top + heightOf(view))
        var y = 0
        for (child in childrenOf(view)) {
            arrange(child, y)
            y += heightOf(child)
        }
    }

    private fun heightOf(view: View): Int = maxOf(20, childrenOf(view).sumOf { heightOf(it) })

    private fun childrenOf(view: View): List<View> =
        if (view is ViewGroup) List(view.childCount) { view.getChildAt(it) } else emptyList()

    fun text(content: String) = RustLabel(context).apply { setText(content) }

    fun view(vararg children: View): ViewGroup = RustView(context).apply { children.forEach { addView(it) } }

    fun pressable(vararg children: View): ViewGroup = RustPressDownLayout(context).apply {
        isClickable = true
        children.forEach { addView(it) }
    }

    /** An `icon` with no name. The backend leaves it out of the tree
     *  (`a11y_policy`); one an author makes an image is in it, and must not
     *  cost the control around it its text. */
    fun icon(authored: Boolean = false): View = ImageView(context).apply {
        if (authored) importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES
    }

    /** A named view, as `a11y_policy` writes a label. */
    fun <T : View> named(name: String, view: T): T = view.apply {
        contentDescription = name
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES
    }
}

/** #4395: SheetPushRow's shape, a label beside a stack of summary and chevron. */
private fun aPushRowIsReachedAndReadsItsText(context: Context) = Screen(context).run {
    root.addView(pressable(text("Group by"), view(text("Place"), icon())))
    root.addView(pressable(text("Places"), view(text("All"), icon(authored = true))))
    expect("push-row", stops(), listOf("Group by, Place", "Places, All"))
}

/** #4341: text in no control is a stop of its own. */
private fun aPlainTextIsReached(context: Context) = Screen(context).run {
    val title = text("View options")
    root.addView(view(view(title)))
    expect("plain-text", stops(), listOf("View options"))
    title.setText("Filters")
    expect("plain-text", stops(), listOf("Filters"))
}

/** A label on a container replaces its text (docs/accessibility.md), and the
 *  controls in it stay reachable. */
private fun aNamedContainerReadsAsItsName(context: Context) = Screen(context).run {
    val group = named("Crew of 3", view(text("CR"), view(text("3")), pressable(text("Open"))))
    root.addView(group)
    root.addView(named("Close dialog", pressable(text("Close"))))
    expect("named-container", stops(), listOf("Crew of 3", "Open", "Close dialog"))

    // Its label taken away live: its text is read again.
    group.contentDescription = null
    group.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
    expect("named-container", stops(), listOf("CR", "3", "Open", "Close dialog"))

    // A description with no label is only a state ("busy"): the text stays.
    group.contentDescription = "busy"
    group.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
    expect("named-container", stops(), listOf("CR", "3", "Open", "Close dialog"))
}

private fun hiddenTextIsNotReached(context: Context) = Screen(context).run {
    val hide = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
    root.addView(text("own").apply { importantForAccessibility = hide })
    root.addView(view(view(text("inside"))).apply { importantForAccessibility = hide })
    expect("hidden", stops(), emptyList<String>())
}

/** #4396: a link with no label is named by its text, which TalkBack does when
 *  the node has no description, and by its route only when it holds none. */
private fun aLinkIsNamedByItsText(context: Context) = Screen(context).run {
    val link = RustLinkLayout(context).apply { fallbackName = "settings" }
    fun description() = AccessibilityNodeInfo.obtain()
        .also { link.onInitializeAccessibilityNodeInfo(it) }.contentDescription?.toString()
    root.addView(link)
    link.addView(icon())
    expect("link-name", description(), "settings")

    val words = text("Your settings")
    link.addView(view(words))
    expect("link-name", description(), null)

    words.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
    expect("link-name", description(), "settings")

    named("Preferences", link)
    expect("link-name", description(), "Preferences")
}

fun main(args: Array<String>) {
    val context = startLayoutlib(args[0])
    aPushRowIsReachedAndReadsItsText(context)
    aPlainTextIsReached(context)
    aNamedContainerReadsAsItsName(context)
    hiddenTextIsNotReached(context)
    aLinkIsNamedByItsText(context)
    finish("a11y-tree")
}
