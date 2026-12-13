package io.idealyst.runtime

import android.content.Context
import android.view.ViewGroup

/**
 * The app's Rust entry points, under one fixed package so no export name
 * carries the app's own: `idealyst::android_entry!` emits
 * `Java_io_idealyst_runtime_NativeBridge_*` for each native below.
 * [IdealystActivity] is the caller; the library holding the natives must
 * be loaded first (`System.loadLibrary`).
 */
object NativeBridge {
    /** Mount the app in [root], the Activity's content view. */
    @JvmStatic external fun attach(context: Context, root: ViewGroup)

    /**
     * From `onDestroy`, with the Activity being destroyed: the app stops
     * only if it is mounted in that Activity. A new Activity can attach
     * before the old one's `onDestroy`.
     */
    @JvmStatic external fun detach(activity: Context)

    /** Rotation, a multi-window resize, the dark theme, the font scale. */
    @JvmStatic external fun notifyConfigChanged()

    /** The launch intent's link, before [attach]. */
    @JvmStatic external fun setLaunchUrl(url: String)

    /** A link while running (`onNewIntent`). */
    @JvmStatic external fun deliverLink(url: String)
}
