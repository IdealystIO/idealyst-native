package io.idealyst.notifications.fcm

import android.content.Context
import com.google.android.gms.tasks.Tasks
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import io.idealyst.notifications.RustNotifications
import java.util.concurrent.TimeUnit

/**
 * The FCM half of `notifications::push_token()` on Android
 * (`notifications/src/android.rs`), which finds this class through the
 * app's class loader: present only when the app depends on the
 * `notifications-fcm` crate.
 *
 * VERIFICATION: compile-checked against firebase-messaging; the token and
 * the delivery need a Firebase project.
 */
object RustFcm {
    /** How long [token] waits for Firebase to answer. */
    private const val TOKEN_TIMEOUT_S = 30L

    /**
     * This device's FCM registration token. Blocks until Firebase answers,
     * so it must not run on the main thread (`Tasks.await` refuses there).
     * Throws with a readable message when Firebase isn't configured or
     * refuses.
     */
    @JvmStatic
    fun token(context: Context): String {
        // `FirebaseInitProvider` initializes the default app at process
        // start from the configuration strings; with `google_app_id` empty
        // it doesn't, and `initializeApp` returns null for the same reason.
        if (FirebaseApp.getApps(context).isEmpty() && FirebaseApp.initializeApp(context) == null) {
            throw IllegalStateException(
                "Firebase isn't configured: set google_app_id, gcm_defaultSenderId, google_api_key and " +
                    "project_id under [package.metadata.idealyst.app.android.strings] (from google-services.json)"
            )
        }
        return Tasks.await(FirebaseMessaging.getInstance().token, TOKEN_TIMEOUT_S, TimeUnit.SECONDS)
    }
}

/**
 * Posts each push the `push` server crate sends: a data message whose
 * `idealyst` entry is the client payload, shown through the notifications
 * shim like a local post. A message without it belongs to someone else and
 * is left alone. Runs on a background thread Firebase provides.
 */
class IdealystMessagingService : FirebaseMessagingService() {
    override fun onMessageReceived(message: RemoteMessage) {
        val payload = message.data["idealyst"] ?: return
        RustNotifications.showPush(this, payload)
    }

    /** The app asks for the token at every launch (`push_token()`), so a new one needs no handling here. */
    override fun onNewToken(token: String) {}
}
