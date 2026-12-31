package io.idealyst.runtime

import android.content.Context
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.TextView

/**
 * The container behind a `link`. With no label from the author it carries no
 * content description, so TalkBack names it by the text in it, as a browser
 * names an `<a>`. One that holds nothing with a name (a bare icon) is named by
 * [fallbackName], where it goes. Decided when the node is asked for, so it
 * follows the link's content.
 */
class RustLinkLayout(context: Context) : RustFrameLayout(context) {
    /** The route of an in-app link, the URL of an external one. */
    var fallbackName: String? = null

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        if (contentDescription.isNullOrEmpty() && !holdsName(this)) info.contentDescription = fallbackName
    }

    private fun holdsName(group: ViewGroup): Boolean =
        (0 until group.childCount).any { i ->
            val child = group.getChildAt(i)
            when {
                child.visibility != View.VISIBLE -> false
                child.importantForAccessibility == View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS -> false
                named(child) -> true
                else -> child is ViewGroup && holdsName(child)
            }
        }

    private fun named(view: View): Boolean {
        if (view.importantForAccessibility == View.IMPORTANT_FOR_ACCESSIBILITY_NO) return false
        val text = (view as? RustLabel)?.getText() ?: (view as? TextView)?.text
        return !view.contentDescription.isNullOrBlank() || !text.isNullOrBlank()
    }
}
