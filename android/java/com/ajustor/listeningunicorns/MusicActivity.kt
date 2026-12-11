package com.ajustor.listeningunicorns

import android.Manifest
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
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
    }

    override fun onResume() {
        super.onResume()
        report() // the permission may have changed in the system settings
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        report()
    }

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
        releaseAudio()
        super.onDestroy()
    }

    private fun hasStorage() = checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun asked() = getPreferences(MODE_PRIVATE).getBoolean(ASKED, false)

    private fun report() = nativeStorage(hasStorage())

    private external fun nativeAttach()

    private external fun nativeStorage(granted: Boolean)

    private external fun nativeAudioFocus(change: Int)

    private companion object {
        const val REQUEST = 0x4d50
        const val ASKED = "storage_asked"
        const val NOISY = 100
    }
}
