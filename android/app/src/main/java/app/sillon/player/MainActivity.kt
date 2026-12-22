package app.sillon.player

import android.app.NativeActivity
import android.content.Intent
import android.os.Bundle

/** Hosts the Rust interface. Everything that is drawn comes from there. */
class MainActivity : NativeActivity() {
    private lateinit var platform: Platform

    override fun onCreate(savedInstanceState: Bundle?) {
        platform = Platform(this)
        // Before the native thread starts, which happens in `super.onCreate`.
        NativeBridge.attach(platform)
        super.onCreate(savedInstanceState)
        platform.watchConnectivity()
        deliverRedirect(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        deliverRedirect(intent)
    }

    /** Reached when nothing in the interface used the back key. Rust knows which page to close. */
    @Deprecated("Replaced by OnBackInvokedCallback, which bypasses the native input queue")
    override fun onBackPressed() = NativeBridge.onBack()

    override fun onDestroy() {
        platform.release()
        super.onDestroy()
    }

    /** Any app can send this intent: Rust checks the `state` parameter before trusting it. */
    private fun deliverRedirect(intent: Intent?) {
        val url = intent?.data ?: return
        if (intent.action == Intent.ACTION_VIEW && url.scheme == "sillon") {
            NativeBridge.onRedirect(url.toString())
            // Consumed: a rotation must not deliver it twice.
            intent.data = null
        }
    }
}
