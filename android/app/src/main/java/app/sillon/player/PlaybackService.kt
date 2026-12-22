package app.sillon.player

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.drawable.Icon
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.os.PowerManager
import android.util.Log

/** What the music asks of the system. Same order as in Rust, which sends the rank. */
enum class SessionActivity {
    PLAYING,
    LOADING,

    /** Silent until another app gives the output back. */
    INTERRUPTED,
    PAUSED,
    ;

    /** Music is wanted now: it takes the output, and the phone stays awake. */
    val wantsSound get() = this == PLAYING || this == LOADING

    /** It goes on by itself. From the background, the system only lets a service that never left it. */
    val staysInForeground get() = this != PAUSED
}

data class NowPlaying(
    val title: String,
    val artist: String,
    val album: String,
    val artworkPath: String?,
    val durationMs: Long,
    val positionMs: Long,
    val activity: SessionActivity,
    val liked: Boolean,
)

/**
 * Keeps the process alive while Sillon plays in the app, and shows the player to the system:
 * notification, lock screen, headset, car. It decides nothing: commands go to Rust, which answers
 * with a new [NowPlaying].
 */
class PlaybackService : Service() {
    private lateinit var session: MediaSession
    private lateinit var audio: AudioManager
    private lateinit var focus: AudioFocusRequest
    private lateinit var wakeLock: PowerManager.WakeLock
    private var hasFocus = false
    private var inForeground = false
    private var watchingNoise = false
    private var artworkPath: String? = null
    private var artwork: Bitmap? = null

    private val noisy =
        object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = Command.BECOMING_NOISY.send()
        }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        audio = getSystemService(AudioManager::class.java)
        focus =
            AudioFocusRequest
                .Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(
                    AudioAttributes
                        .Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                        .build(),
                ).setOnAudioFocusChangeListener(::onFocusChange)
                .build()
        wakeLock =
            getSystemService(PowerManager::class.java)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "sillon:playback")
                .apply { setReferenceCounted(false) }
        session =
            MediaSession(this, "Sillon").apply {
                setCallback(SessionCallback)
                isActive = true
            }
        notifications().createNotificationChannel(
            NotificationChannel(
                CHANNEL,
                getString(R.string.playback_channel),
                NotificationManager.IMPORTANCE_LOW,
            ).apply { setShowBadge(false) },
        )
        running = this
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val command = intent?.getIntExtra(EXTRA_COMMAND, NO_COMMAND)
        Command.entries.firstOrNull { it.code == command }?.send()
        // Dismissed: showing it once more would bring back what the user just swiped away.
        if (command == Command.STOP.code) pending = null
        val state = pending
        // The system was promised a notification, whatever happened since: without it, the whole
        // app crashes.
        if (starting) enterForeground(notification(state ?: NOTHING))
        starting = false
        if (state != null) show(state) else stopSelf()
        // Without the Rust side there is nothing to resume: never restart alone.
        return START_NOT_STICKY
    }

    /** The app was swiped away. Its native side ends with the window, and the music with it. */
    override fun onTaskRemoved(rootIntent: Intent?) = stopSelf()

    override fun onDestroy() {
        running = null
        setSounding(false)
        audio.abandonAudioFocusRequest(focus)
        stopForeground(STOP_FOREGROUND_REMOVE)
        // Paused, it was no longer tied to the service: it would outlive the app.
        notifications().cancel(NOTIFICATION)
        session.release()
        super.onDestroy()
    }

    private fun show(state: NowPlaying) {
        if (state.artworkPath != artworkPath) {
            artworkPath = state.artworkPath
            artwork = state.artworkPath?.let(BitmapFactory::decodeFile)
        }
        session.setMetadata(
            MediaMetadata
                .Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, state.title)
                .putString(MediaMetadata.METADATA_KEY_ARTIST, state.artist)
                .putString(MediaMetadata.METADATA_KEY_ALBUM, state.album)
                .putLong(MediaMetadata.METADATA_KEY_DURATION, state.durationMs)
                .putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, artwork)
                .build(),
        )
        session.setPlaybackState(
            PlaybackState
                .Builder()
                .setActions(ACTIONS)
                .addCustomAction(LIKE, getString(likeLabel(state)), likeIcon(state))
                .setState(
                    when (state.activity) {
                        SessionActivity.PLAYING -> PlaybackState.STATE_PLAYING
                        SessionActivity.LOADING -> PlaybackState.STATE_BUFFERING
                        SessionActivity.INTERRUPTED, SessionActivity.PAUSED -> PlaybackState.STATE_PAUSED
                    },
                    state.positionMs,
                    if (state.activity == SessionActivity.PLAYING) 1f else 0f,
                ).build(),
        )
        if (state.activity.staysInForeground && !inForeground) {
            enterForeground(notification(state))
        } else {
            notifications().notify(NOTIFICATION, notification(state))
        }
        setSounding(state.activity.wantsSound)
        // Paused: the notification stays but can be dismissed, and the process can be reclaimed.
        if (!state.activity.staysInForeground) leaveForeground()
    }

    /**
     * Refused by the system when Sillon is in the background for too long. Music then goes on for
     * as long as the process lives, which is better than a crash.
     */
    private fun enterForeground(notification: Notification) {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(NOTIFICATION, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
            } else {
                startForeground(NOTIFICATION, notification)
            }
            inForeground = true
        } catch (refused: IllegalStateException) {
            Log.w(TAG, "the service stays in the background", refused)
        }
    }

    private fun leaveForeground() {
        inForeground = false
        stopForeground(STOP_FOREGROUND_DETACH)
    }

    private fun notifications() = getSystemService(NotificationManager::class.java)

    private fun setSounding(sounding: Boolean) {
        if (sounding) {
            if (!hasFocus) {
                hasFocus = audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
                if (!hasFocus) Command.FOCUS_LOST.send()
            }
            // Bounded, and renewed at each track: a bug can never hold the processor awake forever.
            wakeLock.acquire(WAKE_LIMIT_MS)
        } else if (wakeLock.isHeld) {
            wakeLock.release()
        }
        if (sounding != watchingNoise) {
            watchingNoise = sounding
            if (sounding) {
                registerReceiver(noisy, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
            } else {
                unregisterReceiver(noisy)
            }
        }
    }

    private fun onFocusChange(change: Int) {
        when (change) {
            AudioManager.AUDIOFOCUS_GAIN -> {
                hasFocus = true
                Command.FOCUS_GAINED.send()
            }
            AudioManager.AUDIOFOCUS_LOSS -> {
                hasFocus = false
                Command.FOCUS_LOST.send()
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                // The system gives it back at the end. Pressing play before that asks again.
                hasFocus = false
                Command.FOCUS_LOST_TRANSIENT.send()
            }
            // AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK: the system lowers the volume by itself.
        }
    }

    private fun notification(state: NowPlaying): Notification {
        val playPause =
            if (state.activity.wantsSound) {
                action(R.drawable.ic_pause, R.string.action_pause, Command.PAUSE)
            } else {
                action(R.drawable.ic_play, R.string.action_play, Command.PLAY)
            }
        return Notification
            .Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_mark)
            .setContentTitle(state.title)
            .setContentText(state.artist)
            .setLargeIcon(artwork)
            .setColor(getColor(R.color.ink))
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setOngoing(state.activity.staysInForeground)
            .setShowWhen(false)
            .setContentIntent(openApp())
            .setDeleteIntent(command(Command.STOP))
            .addAction(action(likeIcon(state), likeLabel(state), Command.TOGGLE_LIKE))
            .addAction(action(R.drawable.ic_previous, R.string.action_previous, Command.PREVIOUS))
            .addAction(playPause)
            .addAction(action(R.drawable.ic_next, R.string.action_next, Command.NEXT))
            .setStyle(
                Notification
                    .MediaStyle()
                    .setMediaSession(session.sessionToken)
                    .setShowActionsInCompactView(1, 2, 3),
            ).build()
    }

    private fun likeIcon(state: NowPlaying) = if (state.liked) R.drawable.ic_liked else R.drawable.ic_like

    private fun likeLabel(state: NowPlaying) = if (state.liked) R.string.action_unlike else R.string.action_like

    private fun action(icon: Int, label: Int, command: Command): Notification.Action =
        Notification.Action
            .Builder(Icon.createWithResource(this, icon), getString(label), command(command))
            .build()

    private fun command(command: Command): PendingIntent =
        PendingIntent.getService(
            this,
            command.code,
            Intent(this, PlaybackService::class.java).putExtra(EXTRA_COMMAND, command.code),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

    private fun openApp(): PendingIntent =
        PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )

    private object SessionCallback : MediaSession.Callback() {
        override fun onPlay() = Command.PLAY.send()

        override fun onPause() = Command.PAUSE.send()

        override fun onSkipToNext() = Command.NEXT.send()

        override fun onSkipToPrevious() = Command.PREVIOUS.send()

        override fun onStop() = Command.STOP.send()

        override fun onSeekTo(pos: Long) = Command.SEEK_TO.send(pos)

        override fun onCustomAction(action: String, extras: Bundle?) {
            if (action == LIKE) Command.TOGGLE_LIKE.send()
        }
    }

    companion object {
        private const val TAG = "PlaybackService"
        private const val CHANNEL = "playback"
        private const val NOTIFICATION = 1
        private const val EXTRA_COMMAND = "command"
        private const val NO_COMMAND = -1
        private const val LIKE = "like"
        private const val WAKE_LIMIT_MS = 30 * 60 * 1000L
        private const val ACTIONS =
            PlaybackState.ACTION_PLAY or
                PlaybackState.ACTION_PAUSE or
                PlaybackState.ACTION_PLAY_PAUSE or
                PlaybackState.ACTION_SKIP_TO_NEXT or
                PlaybackState.ACTION_SKIP_TO_PREVIOUS or
                PlaybackState.ACTION_STOP or
                PlaybackState.ACTION_SEEK_TO

        // Main thread only, like every call to this service.
        private var running: PlaybackService? = null
        private var pending: NowPlaying? = null

        /** Asked to start, and not there yet. */
        private var starting = false
        private val NOTHING = NowPlaying("", "", "", null, 0, 0, SessionActivity.PAUSED, liked = false)

        fun publish(context: Context, state: NowPlaying) {
            pending = state
            val service = running
            when {
                service != null -> service.show(state)
                // Paused before anything was shown: no notification out of nowhere.
                state.activity.wantsSound && !starting -> start(context)
            }
        }

        private fun start(context: Context) {
            try {
                context.startForegroundService(Intent(context, PlaybackService::class.java))
                starting = true
            } catch (refused: IllegalStateException) {
                // From the background for too long. Tried again at the next change.
                Log.w(TAG, "the service cannot start", refused)
            }
        }

        fun end(context: Context) {
            pending = null
            // Still starting: it stops by itself once it has kept its promise to the system.
            if (!starting) context.stopService(Intent(context, PlaybackService::class.java))
        }
    }
}
