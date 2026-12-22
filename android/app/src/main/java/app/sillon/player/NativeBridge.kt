package app.sillon.player

/** Calls into Rust. Implemented in `crates/android/src/bridge.rs`. */
object NativeBridge {
    init {
        System.loadLibrary("sillon")
    }

    /** Gives Rust the object it uses to reach the system. Called before `android_main` starts. */
    external fun attach(platform: Platform)

    external fun onCommand(command: Int, value: Long)

    external fun onRedirect(url: String)

    external fun onConnectivity(online: Boolean)

    external fun onBack()
}

/** Mirrors `MediaCommand` in Rust. The codes are the contract between the two sides. */
enum class Command(val code: Int) {
    PLAY(0),
    PAUSE(1),
    TOGGLE_PLAY(2),
    NEXT(3),
    PREVIOUS(4),
    STOP(5),
    SEEK_TO(6),
    TOGGLE_LIKE(7),
    FOCUS_LOST_TRANSIENT(8),
    FOCUS_LOST(9),
    FOCUS_GAINED(10),
    BECOMING_NOISY(11),
    ;

    fun send(value: Long = 0) = NativeBridge.onCommand(code, value)
}
