package com.ajustor.listeningunicorns

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.media.MediaMetadata
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.VolumeProvider
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.IBinder
import android.util.Log
import android.view.KeyEvent

/**
 * "Now playing" foreground service: while music plays, Android keeps the
 * app running in the background instead of freezing it (which stopped the
 * music). It also owns the MediaSession and the MediaStyle notification, so
 * the shade, the lock screen, headsets and cars can drive playback.
 * Driven from the main thread by [show] and [hide]; holds no reference to
 * the activity.
 */
class PlaybackService : Service() {

    private var session: MediaSession? = null
    private var foreground = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        instance = this
        session = MediaSession(this, "listeningUnicorns").apply {
            setCallback(object : MediaSession.Callback() {
                override fun onPlay() = command(CMD_PLAY, 0)
                override fun onPause() = command(CMD_PAUSE, 0)
                override fun onSkipToNext() = command(CMD_NEXT, 0)
                override fun onSkipToPrevious() = command(CMD_PREVIOUS, 0)
                override fun onSeekTo(pos: Long) = command(CMD_SEEK, pos)
                override fun onStop() = command(CMD_STOP, 0)

                // Headsets track the play state themselves, and some get it
                // wrong (the audio output stays open while paused, so they
                // keep seeing a stream): their play or pause key toggles.
                override fun onMediaButtonEvent(intent: Intent): Boolean {
                    val event = keyEvent(intent) ?: return super.onMediaButtonEvent(intent)
                    if (!isPlayPauseKey(event.keyCode)) return super.onMediaButtonEvent(intent)
                    if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
                        command(CMD_TOGGLE, 0)
                    }
                    return true
                }
            })
            // After the system stops this idle service, a media key restarts
            // it (plain startService) with a toggle.
            setMediaButtonReceiver(
                PendingIntent.getService(
                    this@PlaybackService,
                    5,
                    Intent(this@PlaybackService, PlaybackService::class.java)
                        .setAction(ACTION_MEDIA_BUTTON_RESTART),
                    // Mutable: the system fills in the KeyEvent extra.
                    PendingIntent.FLAG_MUTABLE,
                ),
            )
            // Tapping the lock-screen / Quick Settings player opens the app.
            setSessionActivity(
                PendingIntent.getActivity(
                    this@PlaybackService,
                    0,
                    Intent(this@PlaybackService, MusicActivity::class.java)
                        .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                ),
            )
            isActive = true
        }
        applyRemote()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val code = when (intent?.action) {
            ACTION_PREVIOUS -> CMD_PREVIOUS
            ACTION_TOGGLE -> CMD_TOGGLE
            ACTION_NEXT -> CMD_NEXT
            ACTION_STOP -> CMD_STOP
            ACTION_MEDIA_BUTTON_RESTART -> intent?.let { mediaKeyCode(it) }
            else -> null
        }
        if (code != null) {
            // Button tap, swipe-away or media key: a plain startService, so no
            // startForeground is owed. Forward the command and let Rust push
            // the new state (no re-render of the old one). With nothing
            // desired (process restarted, playback over) there is nothing to
            // drive and the native side may not be loaded: stop quietly.
            if (desired != null) command(code, 0) else stop()
            return START_NOT_STICKY
        }
        if (intent?.action == ACTION_MEDIA_BUTTON_RESTART) {
            // Key ignored (up event, repeat, unknown key): nothing to do.
            if (desired == null) stop()
            return START_NOT_STICKY
        }
        // Started with startForegroundService: startForeground comes first,
        // whatever was asked meanwhile.
        val state = desired
        if (state == null) {
            post(State("", "", "", 0, 0, false, null), true)
            stop()
        } else {
            post(state, true)
        }
        return START_NOT_STICKY
    }

    /** Swiped away from the recent apps: closing the app stops the music. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        closeApp(this)
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        if (instance === this && desired != null) {
            // Stopped by the system while paused (not by stop()): the session
            // dies with us, so drop the notification rather than leave dead
            // controls behind.
            getSystemService(NotificationManager::class.java).cancel(ID)
        }
        if (instance === this) instance = null
        releaseCastLocks()
        session?.release()
        session = null
        super.onDestroy()
    }

    /** Native command of a media key that restarted the service, if it counts. */
    private fun mediaKeyCode(intent: Intent): Int? {
        val event = keyEvent(intent)
        if (event == null || event.action != KeyEvent.ACTION_DOWN || event.repeatCount != 0) return null
        return when {
            isPlayPauseKey(event.keyCode) -> CMD_TOGGLE
            event.keyCode == KeyEvent.KEYCODE_MEDIA_NEXT -> CMD_NEXT
            event.keyCode == KeyEvent.KEYCODE_MEDIA_PREVIOUS -> CMD_PREVIOUS
            event.keyCode == KeyEvent.KEYCODE_MEDIA_STOP -> CMD_STOP
            else -> null
        }
    }

    private fun keyEvent(intent: Intent): KeyEvent? =
        if (Build.VERSION.SDK_INT >= 33) {
            intent.getParcelableExtra(Intent.EXTRA_KEY_EVENT, KeyEvent::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra<KeyEvent>(Intent.EXTRA_KEY_EVENT)
        }

    /** Play, pause, play/pause or the headset hook: all toggle. */
    private fun isPlayPauseKey(code: Int) = when (code) {
        KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE, KeyEvent.KEYCODE_HEADSETHOOK,
        KeyEvent.KEYCODE_MEDIA_PLAY, KeyEvent.KEYCODE_MEDIA_PAUSE -> true
        else -> false
    }

    /** Pushes a state to the session and the notification. */
    private fun render(state: State) = post(state, false)

    private fun post(state: State, forceForeground: Boolean) {
        publish(state)
        refreshWidget(this)
        val manager = getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(CHANNEL) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "Lecture", NotificationManager.IMPORTANCE_LOW),
            )
        }
        val notification = build(state)
        if (state.playing || forceForeground || casting) {
            try {
                if (Build.VERSION.SDK_INT >= 29) {
                    startForeground(ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
                } else {
                    startForeground(ID, notification)
                }
                foreground = true
            } catch (e: RuntimeException) {
                // Refused (background start rules, e.g. resuming from a
                // headset after the app was backgrounded without an
                // exemption): keep the notification as a plain one.
                Log.w(TAG, "startForeground refused", e)
                if (forceForeground && !foreground) {
                    stop()
                    return
                }
                manager.notify(ID, notification)
            }
        } else {
            manager.notify(ID, notification)
        }
        if (!state.playing && !casting && foreground) {
            // Paused: the notification stays, but can be swiped away.
            stopForeground(STOP_FOREGROUND_DETACH)
            foreground = false
            manager.notify(ID, notification)
        }
    }

    private fun publish(state: State) {
        val s = session ?: return
        val metadata = MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_TITLE, state.title)
            .putString(MediaMetadata.METADATA_KEY_ARTIST, state.artist)
            .putString(MediaMetadata.METADATA_KEY_ALBUM, state.album)
            .putLong(MediaMetadata.METADATA_KEY_DURATION, state.durationMs)
        if (state.cover != null) {
            metadata.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, state.cover)
        }
        s.setMetadata(metadata.build())
        s.setPlaybackState(
            PlaybackState.Builder()
                .setActions(
                    PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or
                        PlaybackState.ACTION_PLAY_PAUSE or PlaybackState.ACTION_SKIP_TO_NEXT or
                        PlaybackState.ACTION_SKIP_TO_PREVIOUS or PlaybackState.ACTION_SEEK_TO or
                        PlaybackState.ACTION_STOP,
                )
                .setState(
                    if (state.playing) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED,
                    state.positionMs,
                    if (state.playing) 1f else 0f,
                )
                .build(),
        )
    }

    private fun build(state: State): Notification {
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MusicActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val builder = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(state.title.ifEmpty { "Lecture en cours" })
            .setContentText(state.artist.ifEmpty { "listeningUnicorns" })
            .setSubText(state.album.ifEmpty { null })
            .setContentIntent(open)
            .setOngoing(state.playing)
            .setShowWhen(false)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .addAction(action(android.R.drawable.ic_media_previous, "Précédent", ACTION_PREVIOUS, 1))
            .addAction(
                if (state.playing) {
                    action(android.R.drawable.ic_media_pause, "Pause", ACTION_TOGGLE, 2)
                } else {
                    action(android.R.drawable.ic_media_play, "Lecture", ACTION_TOGGLE, 2)
                },
            )
            .addAction(action(android.R.drawable.ic_media_next, "Suivant", ACTION_NEXT, 3))
            .setStyle(
                Notification.MediaStyle()
                    .setMediaSession(session?.sessionToken)
                    .setShowActionsInCompactView(0, 1, 2),
            )
        if (state.cover != null) builder.setLargeIcon(state.cover)
        if (!state.playing) builder.setDeleteIntent(servicePending(ACTION_STOP, 4))
        return builder.build()
    }

    private fun servicePending(action: String, request: Int) = PendingIntent.getService(
        this,
        request,
        Intent(this, PlaybackService::class.java).setAction(action),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun action(icon: Int, label: String, action: String, request: Int) =
        Notification.Action.Builder(
            android.graphics.drawable.Icon.createWithResource(this, icon),
            label,
            servicePending(action, request),
        ).build()

    /** Routes the volume keys to the cast device while casting, else back to the phone. */
    private fun applyRemote() {
        val s = session ?: return
        if (casting) {
            val provider = remoteProvider ?: object : VolumeProvider(VOLUME_CONTROL_ABSOLUTE, STEPS, remoteStep) {
                override fun onSetVolumeTo(volume: Int) = changeRemote(volume)
                override fun onAdjustVolume(direction: Int) = changeRemote(currentVolume + direction)
            }.also { remoteProvider = it }
            s.setPlaybackToRemote(provider)
        } else {
            s.setPlaybackToLocal(
                AudioAttributes.Builder().setLegacyStreamType(AudioManager.STREAM_MUSIC).build(),
            )
        }
    }

    private fun stop() {
        // Forgotten now, not at onDestroy: a show() right after starts a
        // fresh service instead of updating this stopping one.
        if (instance === this) instance = null
        foreground = false
        stopForeground(STOP_FOREGROUND_REMOVE)
        getSystemService(NotificationManager::class.java).cancel(ID)
        refreshWidget(this)
        stopSelf()
    }

    /** What the notification and the session display. */
    private class State(
        val title: String,
        val artist: String,
        val album: String,
        val durationMs: Long,
        val positionMs: Long,
        val playing: Boolean,
        val cover: Bitmap?,
    )

    companion object {
        private const val TAG = "PlaybackService"
        private const val CHANNEL = "playback"
        private const val ID = 0x4c55

        const val ACTION_PREVIOUS = "com.ajustor.listeningunicorns.PREVIOUS"
        const val ACTION_TOGGLE = "com.ajustor.listeningunicorns.TOGGLE"
        const val ACTION_NEXT = "com.ajustor.listeningunicorns.NEXT"
        const val ACTION_MEDIA_BUTTON_RESTART = "com.ajustor.listeningunicorns.MEDIA_BUTTON_RESTART"
        const val ACTION_STOP = "com.ajustor.listeningunicorns.STOP"

        // Codes of the native MediaCommand.
        private const val CMD_PLAY = 0
        private const val CMD_PAUSE = 1
        private const val CMD_TOGGLE = 2
        private const val CMD_NEXT = 3
        private const val CMD_PREVIOUS = 4
        private const val CMD_SEEK = 5
        private const val CMD_STOP = 6

        private const val STEPS = 20

        /** A cast is on: locks held, service in the foreground, remote volume. Main thread only. */
        private var casting = false
        private var remoteStep = STEPS / 2
        private var remoteProvider: VolumeProvider? = null
        private var wakeLock: PowerManager.WakeLock? = null
        private var wifiLock: WifiManager.WifiLock? = null
        private var appContext: Context? = null
        private val main = Handler(Looper.getMainLooper())

        /** Main thread only. */
        private var instance: PlaybackService? = null

        /** What should be shown; null once playback stopped. Main thread only. */
        private var desired: State? = null

        @JvmStatic
        external fun nativeMediaCommand(code: Int, arg: Long)

        @JvmStatic
        external fun nativeCastStop()

        @JvmStatic
        external fun nativeRemoteVolume(level: Float)

        /** The activity registers itself to give the casting state a context. Main thread only. */
        fun attach(activity: MusicActivity) {
            appContext = activity.applicationContext
        }

        /** Whether a cast is on (the activity's volume keys follow it). Main thread only. */
        fun isCasting() = casting

        /** A cast starts or ends (any thread). */
        @JvmStatic
        fun casting(on: Boolean) {
            main.post { applyCasting(on) }
        }

        /** The cast device's volume, 0..=1 (any thread). */
        @JvmStatic
        fun remoteVolume(level: Float) {
            main.post {
                remoteStep = Math.round(level.coerceIn(0f, 1f) * STEPS)
                remoteProvider?.currentVolume = remoteStep
            }
        }

        private fun changeRemote(step: Int) {
            remoteStep = step.coerceIn(0, STEPS)
            remoteProvider?.currentVolume = remoteStep
            try {
                nativeRemoteVolume(remoteStep / STEPS.toFloat())
            } catch (e: UnsatisfiedLinkError) {
                Log.w(TAG, "native library not loaded", e)
            }
        }

        private fun applyCasting(on: Boolean) {
            casting = on
            if (on) acquireCastLocks() else releaseCastLocks()
            if (!on) remoteProvider = null
            MusicActivity.current?.applyVolumeStream()
            val running = instance
            if (running != null) {
                running.applyRemote()
                // Foreground rule changes: re-render what is shown.
                desired?.let { running.render(it) }
            }
        }

        private fun acquireCastLocks() {
            val context = appContext ?: return
            // Past its timeout a wake lock is still there but no longer held.
            if (wakeLock?.isHeld != true) {
                val lock = wakeLock ?: context.getSystemService(PowerManager::class.java)
                    .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "listeningUnicorns:cast")
                    .apply { setReferenceCounted(false) }
                lock.acquire(MAX_CAST_LOCK_MS)
                wakeLock = lock
            }
            if (wifiLock?.isHeld != true) {
                val wifi = context.getSystemService(WifiManager::class.java)
                @Suppress("DEPRECATION")
                val lock = wifiLock ?: wifi?.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "listeningUnicorns:cast")
                    ?.apply { setReferenceCounted(false) }
                lock?.acquire()
                wifiLock = lock
            }
        }

        private fun releaseCastLocks() {
            wakeLock?.let { if (it.isHeld) it.release() }
            wakeLock = null
            wifiLock?.let { if (it.isHeld) it.release() }
            wifiLock = null
        }

        private const val MAX_CAST_LOCK_MS = 12L * 60 * 60 * 1000

        private fun command(code: Int, arg: Long) {
            try {
                nativeMediaCommand(code, arg)
            } catch (e: UnsatisfiedLinkError) {
                Log.w(TAG, "native library not loaded", e)
            }
        }

        /** Shows or updates the notification and session. Main thread only. */
        fun show(
            context: Context,
            title: String,
            artist: String,
            album: String,
            durationMs: Long,
            positionMs: Long,
            playing: Boolean,
            cover: Bitmap?,
        ) {
            val state = State(title, artist, album, durationMs, positionMs, playing, cover)
            desired = state
            if (casting) acquireCastLocks() // a restarted service re-takes what it lost
            val running = instance
            if (running != null) {
                running.render(state)
            } else {
                try {
                    context.startForegroundService(Intent(context, PlaybackService::class.java))
                } catch (_: RuntimeException) {
                    // Refused in the background: playback goes on without it.
                }
            }
        }

        /**
         * The user closed the app: the music stops, and with no download left
         * the process ends, audio engine included. Main thread only.
         */
        fun closeApp(context: Context) {
            try {
                nativeCastStop()
            } catch (e: UnsatisfiedLinkError) {
                Log.w(TAG, "native library not loaded", e)
            }
            command(CMD_STOP, 0)
            hide()
            PlayerWidget.update(context, null, "", false, null)
            if (!DownloadService.busy) android.os.Process.killProcess(android.os.Process.myPid())
        }

        /** Shows the known state on the home-screen widgets. Main thread only. */
        fun refreshWidget(context: Context) {
            val d = desired
            PlayerWidget.update(context, d?.title, d?.artist ?: "", d?.playing ?: false, d?.cover)
        }

        /**
         * A widget button: forwarded like the notification's. With nothing
         * known (the process was restarted for it) the widget shows nothing
         * playing again. Main thread only.
         */
        fun widgetCommand(context: Context, action: String) {
            if (desired == null) {
                refreshWidget(context)
                return
            }
            when (action) {
                PlayerWidget.ACTION_PREVIOUS -> command(CMD_PREVIOUS, 0)
                PlayerWidget.ACTION_TOGGLE -> command(CMD_TOGGLE, 0)
                PlayerWidget.ACTION_NEXT -> command(CMD_NEXT, 0)
            }
        }

        /** Main thread only. */
        fun hide() {
            desired = null
            instance?.stop()
        }
    }
}
