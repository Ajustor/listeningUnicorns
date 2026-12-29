package com.ajustor.listeningunicorns

import android.Manifest
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.storage.StorageManager
import android.provider.Settings
import android.system.Os
import android.widget.Toast
import dev.rune.RuneActivity
import java.io.File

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
        // Android sets no HOME: without these, Rust's config folder resolves
        // to nothing and the settings are never saved.
        try {
            Os.setenv("XDG_CONFIG_HOME", filesDir.absolutePath, true)
            Os.setenv("XDG_DATA_HOME", filesDir.absolutePath, false)
            Os.setenv("HOME", filesDir.absolutePath, false)
            // The streaming cache goes where Android's "clear cache" frees it.
            Os.setenv("XDG_CACHE_HOME", cacheDir.absolutePath, true)
        } catch (_: Exception) {
        }
        // Where that cache went before (under HOME): nothing reads it any more.
        try {
            java.io.File(filesDir, ".cache/listening-unicorns/stream").deleteRecursively()
        } catch (_: Exception) {
        }
        super.onCreate(savedInstanceState) // loads liblistening_unicorns.so
        nativeAttach()
        report()
        if (!hasStorage() && !asked()) requestStorage()
        // Volume keys change the media volume even while paused, and the
        // in-app slider follows them.
        PlaybackService.attach(this)
        current = this
        applyVolumeStream()
        contentResolver.registerContentObserver(Settings.System.CONTENT_URI, true, volumeObserver)
        reportVolume()
    }

    override fun onResume() {
        super.onResume()
        report() // the permission may have changed in the system settings
        applyVolumeStream()
        reportVolume()
        nativeForeground(true)
    }

    override fun onPause() {
        nativeForeground(false)
        super.onPause()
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

    /**
     * Called from Rust, on any thread: where the mounted memory cards are,
     * one path per line (empty without a card). Apps can't list /storage, so
     * only Android can tell.
     */
    fun removableVolumes(): String =
        (getSystemService(STORAGE_SERVICE) as StorageManager).storageVolumes
            .filter {
                !it.isPrimary &&
                    (it.state == Environment.MEDIA_MOUNTED || it.state == Environment.MEDIA_MOUNTED_READ_ONLY)
            }
            .mapNotNull { volume ->
                if (Build.VERSION.SDK_INT >= 30) {
                    volume.directory?.absolutePath
                } else {
                    volume.uuid?.let { "/storage/$it" }
                }
            }
            .joinToString("\n")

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

    // ── Cast ─────────────────────────────────────────────────────────────────

    /** Called from Rust: the name the other devices see. */
    fun deviceName(): String =
        Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)
            ?.takeIf { it.isNotBlank() } ?: Build.MODEL

    /**
     * Called from Rust, on any thread: lets mDNS packets reach the app. The
     * lock belongs to the process, not to this activity: it outlives a
     * rotation, and a receiver playing in the background keeps it.
     */
    fun setMulticast(on: Boolean) = setMulticast(applicationContext, on)

    /** Called from Rust: opens the Bandcamp login page. */
    fun bandcampLogin() {
        runOnUiThread {
            startActivity(Intent(this, BandcampLoginActivity::class.java))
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

    /**
     * Called from Rust, on any thread (the download worker, also with the
     * app in the background): `done` of `total` tracks are finished.
     */
    fun updateDownloads(done: Int, total: Int, title: String) {
        runOnUiThread { DownloadService.show(this, done, total, title) }
    }

    /** Called from Rust, on any thread: the queue is empty. */
    fun stopDownloads() {
        runOnUiThread { DownloadService.hide() }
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

    // ── Now playing ──────────────────────────────────────────────────────────

    // ── Self-update ──────────────────────────────────────────────────────────

    /** An APK is being copied into an install session. Main thread only. */
    private var installing = false

    /** Called from Rust: where to write a downloaded update's APK. */
    fun updateApkPath(): String {
        val dir = File(cacheDir, "updates").apply { mkdirs() }
        return File(dir, UPDATE_APK).absolutePath
    }

    /**
     * Called from Rust, on any thread: hands the APK to Android's package
     * installer (same signing key: an update). Android asks once to allow
     * installs from this app; from Android 12 on, later updates install
     * without asking. The outcome comes back to [UpdateInstallReceiver].
     */
    fun installApk(path: String) {
        runOnUiThread {
            if (!packageManager.canRequestPackageInstalls()) {
                Toast.makeText(
                    this,
                    "Autorise l'installation pour listeningUnicorns, puis touche « Installer ».",
                    Toast.LENGTH_LONG,
                ).show()
                try {
                    startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName")))
                } catch (_: RuntimeException) {
                }
                return@runOnUiThread
            }
            if (installing) return@runOnUiThread
            installing = true
            val context = applicationContext
            Thread {
                try {
                    commitInstall(context, File(path))
                } catch (e: Exception) {
                    runOnUiThread {
                        Toast.makeText(context, "Mise à jour : installation impossible (${e.javaClass.simpleName})", Toast.LENGTH_LONG).show()
                    }
                } finally {
                    runOnUiThread { installing = false }
                }
            }.start()
        }
    }

    /** Called from Rust, on any thread, while music plays (or a call paused it). */
    fun showPlayback(
        title: String,
        artist: String,
        album: String,
        durationMs: Long,
        positionMs: Long,
        playing: Boolean,
        cover: ByteArray?,
    ) {
        // Rust resends the cover on every update: decode it only when it
        // changed, here on the caller's thread rather than the main one.
        val bitmap = coverBitmap(cover)
        runOnUiThread {
            if (Build.VERSION.SDK_INT >= 33 &&
                checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED &&
                !getPreferences(MODE_PRIVATE).getBoolean(ASKED_NOTIFICATIONS, false)
            ) {
                // Without it the notification is hidden; playback goes on anyway.
                getPreferences(MODE_PRIVATE).edit().putBoolean(ASKED_NOTIFICATIONS, true).apply()
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQUEST_NOTIFICATIONS)
            }
            PlaybackService.show(this, title, artist, album, durationMs, positionMs, playing, bitmap)
        }
    }

    private var coverKey: Pair<Int, Int>? = null
    private var coverDecoded: android.graphics.Bitmap? = null

    /** Decoded cover (long side <= 512 px), cached while the bytes are the same. */
    @Synchronized
    private fun coverBitmap(cover: ByteArray?): android.graphics.Bitmap? {
        if (cover == null || cover.isEmpty()) {
            coverKey = null
            coverDecoded = null
            return null
        }
        val key = Pair(cover.size, cover.contentHashCode())
        if (key == coverKey) return coverDecoded
        val bounds = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
        android.graphics.BitmapFactory.decodeByteArray(cover, 0, cover.size, bounds)
        var sample = 1
        var side = maxOf(bounds.outWidth, bounds.outHeight)
        while (side > 512) {
            side /= 2
            sample *= 2
        }
        val options = android.graphics.BitmapFactory.Options().apply { inSampleSize = sample }
        coverDecoded = try {
            android.graphics.BitmapFactory.decodeByteArray(cover, 0, cover.size, options)
        } catch (_: RuntimeException) {
            null
        }
        coverKey = key
        return coverDecoded
    }

    /** Called from Rust, on any thread, once playback stopped. */
    fun hidePlayback() {
        runOnUiThread { PlaybackService.hide() }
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

    /** The volume keys drive the cast device's volume while casting, else the media volume. */
    fun applyVolumeStream() {
        volumeControlStream = if (PlaybackService.isCasting()) {
            AudioManager.USE_DEFAULT_STREAM_TYPE
        } else {
            AudioManager.STREAM_MUSIC
        }
    }

    override fun onDestroy() {
        if (current === this) current = null
        contentResolver.unregisterContentObserver(volumeObserver)
        releaseAudio()
        super.onDestroy()
        // Closed (not rotated or recreated): stop everything.
        if (isFinishing) PlaybackService.closeApp(this)
    }

    private fun hasStorage() = checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun asked() = getPreferences(MODE_PRIVATE).getBoolean(ASKED, false)

    private fun report() = nativeStorage(hasStorage())

    private external fun nativeAttach()

    private external fun nativeStorage(granted: Boolean)

    private external fun nativeAudioFocus(change: Int)

    private external fun nativeVolume(level: Float)

    private external fun nativeForeground(on: Boolean)

    companion object {
        /** The live activity, if any. Main thread only. */
        var current: MusicActivity? = null

        private const val REQUEST = 0x4d50
        private const val REQUEST_NOTIFICATIONS = 0x4d51
        private const val ASKED = "storage_asked"
        private const val ASKED_NOTIFICATIONS = "notifications_asked"
        private const val NOISY = 100

        /** Called by DownloadService's "Annuler tout" action. */
        @JvmStatic
        external fun nativeCancelAll()

        private const val UPDATE_APK = "listening-unicorns-update.apk"

        /** The process's only multicast lock (created on first use). */
        private var multicastLock: WifiManager.MulticastLock? = null

        @Synchronized
        private fun setMulticast(context: Context, on: Boolean) {
            try {
                val lock = multicastLock ?: (context.getSystemService(Context.WIFI_SERVICE) as WifiManager)
                    .createMulticastLock("listeningUnicorns:cast")
                    .apply { setReferenceCounted(false) }
                    .also { multicastLock = it }
                if (on && !lock.isHeld) {
                    lock.acquire()
                } else if (!on && lock.isHeld) {
                    lock.release()
                }
            } catch (_: RuntimeException) {
                // No Wi-Fi service: discovery simply finds nothing.
            }
        }

        /** Writes [apk] into a new install session and commits it. */
        fun commitInstall(context: Context, apk: File) {
            val installer = context.packageManager.packageInstaller
            // A session left over from an attempt that never finished.
            installer.mySessions.forEach { runCatching { installer.abandonSession(it.sessionId) } }
            val size = apk.length()
            val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
                setAppPackageName(context.packageName)
                setSize(size)
                if (Build.VERSION.SDK_INT >= 31) {
                    // Honoured once this app installed itself the last time.
                    setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
                }
            }
            val id = installer.createSession(params)
            try {
                installer.openSession(id).use { session ->
                    apk.inputStream().use { input ->
                        session.openWrite("base.apk", 0, size).use { output ->
                            input.copyTo(output, 64 * 1024)
                            session.fsync(output)
                        }
                    }
                    var flags = PendingIntent.FLAG_UPDATE_CURRENT
                    // The system fills in the status extras.
                    if (Build.VERSION.SDK_INT >= 31) flags = flags or PendingIntent.FLAG_MUTABLE
                    val status = PendingIntent.getBroadcast(
                        context,
                        id,
                        Intent(context, UpdateInstallReceiver::class.java).setPackage(context.packageName),
                        flags,
                    )
                    session.commit(status.intentSender)
                }
            } catch (e: Exception) {
                runCatching { installer.abandonSession(id) }
                throw e
            }
        }
    }
}
