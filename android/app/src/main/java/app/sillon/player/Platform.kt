package app.sillon.player

import android.Manifest
import android.animation.ValueAnimator
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import android.os.Build
import java.util.Locale
import java.util.TimeZone

/**
 * What Rust can ask of the system. Called through JNI from any thread, by method name: renaming
 * something here means renaming it in `crates/android/src/platform.rs`.
 */
class Platform(private val activity: Activity) {
    private val vault = SecretVault(activity.applicationContext)
    private val connectivity = activity.getSystemService(ConnectivityManager::class.java)
    private var askedForNotifications = false

    private val networkCallback =
        object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = NativeBridge.onConnectivity(true)

            override fun onLost(network: Network) =
                NativeBridge.onConnectivity(connectivity.activeNetwork != null)
        }

    fun watchConnectivity() {
        NativeBridge.onConnectivity(connectivity.activeNetwork != null)
        connectivity.registerDefaultNetworkCallback(networkCallback)
    }

    fun release() = connectivity.unregisterNetworkCallback(networkCallback)

    fun filesPath(): String = activity.filesDir.absolutePath

    fun cachePath(): String = activity.cacheDir.absolutePath

    fun languageTag(): String = Locale.getDefault().toLanguageTag()

    /** False when the user removed animations in the system settings. */
    fun animationsEnabled(): Boolean = ValueAnimator.areAnimatorsEnabled()

    fun utcOffsetSeconds(): Int = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 1000

    /**
     * Opens a page in a browser, even when another app claims its address: the official player does
     * so for the page where the user authorizes Sillon, and shows nothing.
     */
    fun openUrl(url: String): Boolean {
        val anyPage = Intent(Intent.ACTION_VIEW, Uri.fromParts("https", "", null))
        val page = Intent(Intent.ACTION_VIEW, Uri.parse(url))
        // The app is chosen for the selector, which only browsers accept, then given the page.
        page.selector = anyPage.addCategory(Intent.CATEGORY_BROWSABLE)
        return start(page)
    }

    /** Opens the official player so that it can be driven remotely. */
    fun launchPlayerApp(): Boolean {
        val intent = activity.packageManager.getLaunchIntentForPackage(PLAYER_PACKAGE) ?: return false
        return start(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    fun leave() = activity.runOnUiThread { activity.moveTaskToBack(true) }

    fun saveSecret(name: String, value: ByteArray): Boolean = vault.save(name, value)

    fun loadSecret(name: String): ByteArray? = vault.load(name)

    fun deleteSecret(name: String) = vault.delete(name)

    @Suppress("LongParameterList") // One JNI call instead of building an object field by field.
    fun publishPlayback(
        title: String,
        artist: String,
        album: String,
        artworkPath: String?,
        durationMs: Long,
        positionMs: Long,
        rank: Int,
        liked: Boolean,
    ) {
        val wanted = SessionActivity.entries[rank]
        val state = NowPlaying(title, artist, album, artworkPath, durationMs, positionMs, wanted, liked)
        activity.runOnUiThread {
            if (wanted.wantsSound) askForNotifications()
            PlaybackService.publish(activity.applicationContext, state)
        }
    }

    fun endPlayback() = activity.runOnUiThread { PlaybackService.end(activity.applicationContext) }

    /** Asked when music first starts, when the reason is obvious. Refusing only hides controls. */
    private fun askForNotifications() {
        if (askedForNotifications || Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        askedForNotifications = true
        val permission = Manifest.permission.POST_NOTIFICATIONS
        if (activity.checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED) {
            activity.requestPermissions(arrayOf(permission), 0)
        }
    }

    private fun start(intent: Intent): Boolean =
        try {
            activity.startActivity(intent)
            true
        } catch (_: ActivityNotFoundException) {
            false
        }

    private companion object {
        const val PLAYER_PACKAGE = "com.spotify.music"
    }
}
