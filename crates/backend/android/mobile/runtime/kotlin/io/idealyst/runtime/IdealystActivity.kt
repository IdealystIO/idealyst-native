package io.idealyst.runtime

import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Bundle
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.fragment.app.FragmentActivity

/**
 * The Activity an idealyst app runs in when built without the CLI
 * (`idealyst-pack gradle`): it loads the app's library, mounts the app in
 * a full-size `FrameLayout`, and forwards to the framework every event it
 * needs from the Activity. Name it in the manifest directly, or subclass
 * it.
 *
 * The library comes from the `io.idealyst.native_lib` meta-data on the
 * activity or the application (`libfoo.so` is `foo`), or from overriding
 * [nativeLibrary].
 *
 * Its manifest entry must keep `android:configChanges` covering
 * orientation, screenSize, screenLayout, smallestScreenSize, keyboard,
 * keyboardHidden, navigation, uiMode, density and fontScale: the
 * framework assumes its Activity is never recreated, and hears about
 * those changes through [onConfigurationChanged]. `launchMode="singleTask"`
 * makes a link re-deliver here ([onNewIntent]) instead of stacking a
 * second Activity, which would mount a second app.
 *
 * A `FragmentActivity` because navigators host each screen as a Fragment.
 */
open class IdealystActivity : FragmentActivity() {
    /** The app's native library name, without `lib` and `.so`. */
    protected open fun nativeLibrary(): String {
        val fromActivity = packageManager
            .getActivityInfo(componentName, PackageManager.GET_META_DATA)
            .metaData?.getString(NATIVE_LIB_KEY)
        // `applicationInfo.metaData` is null unless asked for with
        // GET_META_DATA, so the application's entry is read the same way.
        val fromApp = packageManager
            .getApplicationInfo(packageName, PackageManager.GET_META_DATA)
            .metaData?.getString(NATIVE_LIB_KEY)
        return fromActivity ?: fromApp
            ?: throw IllegalStateException(
                "IdealystActivity: no <meta-data android:name=\"$NATIVE_LIB_KEY\"> naming the app's " +
                    "native library, and nativeLibrary() is not overridden"
            )
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        System.loadLibrary(nativeLibrary())

        // The launch link reaches the navigators before their first mount,
        // so the linked screen opens with its back stack.
        viewIntentUrl(intent)?.let { NativeBridge.setLaunchUrl(it) }

        val root = FrameLayout(this)
        root.layoutParams = ViewGroup.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.MATCH_PARENT,
        )
        setContentView(root)
        NativeBridge.attach(this, root)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        viewIntentUrl(intent)?.let { NativeBridge.deliverLink(it) }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        NativeBridge.notifyConfigChanged()
    }

    /** SDKs that start an Activity for a result register with [RustActivityResult]. */
    @Deprecated("Activity result forwarding for SDKs that use startActivityForResult")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (!RustActivityResult.dispatch(requestCode, resultCode, data)) {
            @Suppress("DEPRECATION")
            super.onActivityResult(requestCode, resultCode, data)
        }
    }

    /** The `permissions` SDK resolves its requests through [RustPermissionsResult]. */
    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (!RustPermissionsResult.dispatch(requestCode, permissions, grantResults)) {
            super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        NativeBridge.detach(this)
    }

    private fun viewIntentUrl(intent: Intent?): String? {
        if (intent == null || intent.action != Intent.ACTION_VIEW) return null
        return intent.data?.toString()
    }

    companion object {
        /** The meta-data key naming the app's native library. */
        const val NATIVE_LIB_KEY = "io.idealyst.native_lib"
    }
}
