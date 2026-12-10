package com.ajustor.listeningunicorns

import android.Manifest
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import dev.rune.RuneActivity

/**
 * Rune's activity plus the storage permission: asks for "Music and audio"
 * on first launch and lets the Rust side ask again (or open the app's
 * settings once Android stops showing the dialog), and audio focus: other
 * players pause while this one plays, and calls or other apps pause it.
 */
class MusicActivity : RuneActivity() {
    private val permission: String
        get() = if (Build.VERSION.SDK_INT >= 33) {
            Manifest.permission.READ_MEDIA_AUDIO
        } else {
            Manifest.permission.READ_EXTERNAL_STORAGE
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState) // loads liblistening_unicorns.so
        nativeAttach()
        report()
        if (!hasStorage() && !asked()) requestStorage()
        // Volume keys change the media volume even while paused, and the
        // in-app slider follows them.
        volumeControlStream = AudioManager.STREAM_MUSIC
        contentResolver.registerContentObserver(Settings.System.CONTENT_URI, true, volumeObserver)
        reportVolume()
    }

    override fun onResume() {
        super.onResume()
        report() // the permission may have changed in the system settings
        reportVolume()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        report()
    }

    /** Called from Rust: the app's own music folder, where downloads land. */
    fun offlineDir(): String = getExternalFilesDir(Environment.DIRECTORY_MUSIC)!!.absolutePath

    /** Called from Rust, on any thread. */
    fun requestStorage() {
        runOnUiThread {
            when {
                hasStorage() -> report()
                // Refused twice: Android no longer shows the dialog.
                asked() && !shouldShowRequestPermissionRationale(permission) -> openSettings()
                else -> {
                    getPreferences(MODE_PRIVATE).edit().putBoolean(ASKED, true).apply()
                    requestPermissions(arrayOf(permission), REQUEST)
                }
            }
        }
    }

    /** Called from Rust, on any thread. */
    fun openSettings() {
        runOnUiThread {
            startActivity(
                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
                    .setData(Uri.fromParts("package", packageName, null)),
            )
        }
    }

    // ── Downloads ────────────────────────────────────────────────────────────

    /** Called from Rust, on any thread: a download batch starts. */
    fun startDownloads() {
        runOnUiThread {
            // Android 13+: ask once. The downloads run even if it is refused
            // (only the notification is hidden).
            if (Build.VERSION.SDK_INT >= 33 &&
                checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED &&
                !getPreferences(MODE_PRIVATE).getBoolean(ASKED_NOTIFICATIONS, false)
            ) {
                getPreferences(MODE_PRIVATE).edit().putBoolean(ASKED_NOTIFICATIONS, true).apply()
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQUEST_NOTIFICATIONS)
            }
            updateDownloads(0, 0, "")
        }
    }

    /** Called from Rust, on any thread: `done` of `total` tracks are finished. */
    fun updateDownloads(done: Int, total: Int, title: String) {
        runOnUiThread {
            try {
                startForegroundService(
                    Intent(this, DownloadService::class.java)
                        .setAction(DownloadService.ACTION_UPDATE)
                        .putExtra(DownloadService.EXTRA_DONE, done)
                        .putExtra(DownloadService.EXTRA_TOTAL, total)
                        .putExtra(DownloadService.EXTRA_TITLE, title),
                )
            } catch (_: RuntimeException) {
                // Background start refused: the downloads go on without a notification.
            }
        }
    }

    /** Called from Rust, on any thread: the queue is empty. */
    fun stopDownloads() {
        // Through the service, so that it stops itself after startForeground.
        runOnUiThread {
            try {
                startForegroundService(
                    Intent(this, DownloadService::class.java).setAction(DownloadService.ACTION_STOP),
                )
            } catch (_: RuntimeException) {
                // Background start refused: no service is running to stop.
            }
        }
    }

    // ── Audio focus ──────────────────────────────────────────────────────────

    private val audio by lazy { getSystemService(AUDIO_SERVICE) as AudioManager }

    private val focusRequest by lazy {
        AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build(),
            )
            .setOnAudioFocusChangeListener { nativeAudioFocus(it) }
            .build()
    }

    /** Headphones unplugged / Bluetooth disconnected: pause like other players. */
    private val noisy = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) nativeAudioFocus(NOISY)
        }
    }
    private var noisyRegistered = false

    /** Called from Rust when playback starts. */
    fun requestAudioFocus() {
        runOnUiThread {
            if (audio.requestAudioFocus(focusRequest) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                nativeAudioFocus(AudioManager.AUDIOFOCUS_LOSS) // e.g. during a call
            }
            if (!noisyRegistered) {
                val filter = IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY)
                if (Build.VERSION.SDK_INT >= 33) {
                    registerReceiver(noisy, filter, RECEIVER_NOT_EXPORTED)
                } else {
                    registerReceiver(noisy, filter)
                }
                noisyRegistered = true
            }
        }
    }

    // ── Volume ───────────────────────────────────────────────────────────────

    private val volumeObserver = object : ContentObserver(Handler(Looper.getMainLooper())) {
        override fun onChange(selfChange: Boolean) = reportVolume()
    }

    private fun reportVolume() {
        val max = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1)
        nativeVolume(audio.getStreamVolume(AudioManager.STREAM_MUSIC).toFloat() / max)
    }

    /** Called from Rust, on any thread: the in-app slider sets the media volume. */
    fun setSystemVolume(level: Float) {
        runOnUiThread {
            val max = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
            val index = Math.round(level * max).coerceIn(0, max)
            try {
                audio.setStreamVolume(AudioManager.STREAM_MUSIC, index, 0)
            } catch (_: SecurityException) {
                // Do Not Disturb may refuse it.
            }
            reportVolume()
        }
    }

    /** Called from Rust when the user pauses or playback ends. */
    fun abandonAudioFocus() {
        runOnUiThread { releaseAudio() }
    }

    private fun releaseAudio() {
        audio.abandonAudioFocusRequest(focusRequest)
        if (noisyRegistered) {
            unregisterReceiver(noisy)
            noisyRegistered = false
        }
    }

    override fun onDestroy() {
        contentResolver.unregisterContentObserver(volumeObserver)
        releaseAudio()
        super.onDestroy()
    }

    private fun hasStorage() = checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun asked() = getPreferences(MODE_PRIVATE).getBoolean(ASKED, false)

    private fun report() = nativeStorage(hasStorage())

    private external fun nativeAttach()

    private external fun nativeStorage(granted: Boolean)

    private external fun nativeAudioFocus(change: Int)

    private external fun nativeVolume(level: Float)

    companion object {
        private const val REQUEST = 0x4d50
        private const val REQUEST_NOTIFICATIONS = 0x4d51
        private const val ASKED = "storage_asked"
        private const val ASKED_NOTIFICATIONS = "notifications_asked"
        private const val NOISY = 100

        /** Called by DownloadService's "Annuler tout" action. */
        @JvmStatic
        external fun nativeCancelAll()
    }
}
