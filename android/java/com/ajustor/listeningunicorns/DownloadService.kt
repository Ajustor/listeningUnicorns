package com.ajustor.listeningunicorns

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager

/**
 * Keeps the process alive while tracks download, with an ongoing
 * notification ("Téléchargement n/total · titre") and a "Annuler tout"
 * action. Driven from the main thread by [show] and [hide], called by the
 * Rust side through MusicActivity even with the app in the background: the
 * running instance is updated (NotificationManager.notify) and stopped
 * directly, never through startForegroundService. Holds a partial wake lock
 * and a Wi-Fi lock while it runs, so the screen going off does not stall
 * the downloads.
 */
class DownloadService : Service() {
    /** startForeground went through on this instance. */
    private var foreground = false
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    /** Android 15 time limit for dataSync services: give up, never crash. */
    override fun onTimeout(startId: Int, fgsType: Int) {
        stop()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_CANCEL) {
            try {
                MusicActivity.nativeCancelAll()
            } catch (_: UnsatisfiedLinkError) {
                // The native library is not loaded: nothing is downloading.
            }
            // Started by the notification alone (no batch here): do not linger.
            if (instance !== this) stopSelf()
            return START_NOT_STICKY
        }
        // Started with startForegroundService: startForeground comes first,
        // whatever was asked meanwhile.
        instance = this
        val wanted = desired
        post(wanted ?: Progress(0, 0, ""))
        if (wanted == null) stop()
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        releaseLocks()
        super.onDestroy()
    }

    private fun post(progress: Progress) {
        val manager = getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(CHANNEL) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "Téléchargements", NotificationManager.IMPORTANCE_LOW),
            )
        }
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MusicActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val cancel = PendingIntent.getService(
            this,
            1,
            Intent(this, DownloadService::class.java).setAction(ACTION_CANCEL),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val (done, total, title) = progress
        val current = if (total > 0) (done + 1).coerceAtMost(total) else 0
        val text = if (total > 0) "Téléchargement $current/$total · $title" else "Téléchargement…"
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle("listeningUnicorns")
            .setContentText(text)
            .setProgress(total, done.coerceIn(0, total.coerceAtLeast(0)), total == 0)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(open)
            .addAction(
                Notification.Action.Builder(
                    Icon.createWithResource(this, android.R.drawable.ic_menu_close_clear_cancel),
                    "Annuler tout",
                    cancel,
                ).build(),
            )
            .build()
        if (foreground) {
            // Already in the foreground: a plain update, allowed from the background.
            manager.notify(NOTIFICATION_ID, notification)
            return
        }
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
            } else {
                startForeground(NOTIFICATION_ID, notification)
            }
            foreground = true
            acquireLocks()
        } catch (_: RuntimeException) {
            // Refused (background start rules): the downloads go on without it.
            stop()
        }
    }

    private fun acquireLocks() {
        if (wakeLock == null) {
            wakeLock = getSystemService(PowerManager::class.java)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "listeningUnicorns:downloads")
                .apply {
                    setReferenceCounted(false)
                    acquire(MAX_LOCK_MS)
                }
        }
        if (wifiLock == null) {
            val wifi = applicationContext.getSystemService(WifiManager::class.java)
            @Suppress("DEPRECATION")
            wifiLock = wifi?.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "listeningUnicorns:downloads")
                ?.apply {
                    setReferenceCounted(false)
                    acquire()
                }
        }
    }

    private fun releaseLocks() {
        wakeLock?.let { if (it.isHeld) it.release() }
        wakeLock = null
        wifiLock?.let { if (it.isHeld) it.release() }
        wifiLock = null
    }

    private fun stop() {
        // Forgotten now, not at onDestroy: a show() right after starts a
        // fresh service instead of updating this stopping one.
        if (instance === this) instance = null
        releaseLocks()
        if (foreground) stopForeground(STOP_FOREGROUND_REMOVE)
        foreground = false
        stopSelf()
    }

    private data class Progress(val done: Int, val total: Int, val title: String)

    companion object {
        const val ACTION_CANCEL = "com.ajustor.listeningunicorns.DOWNLOADS_CANCEL"
        private const val CHANNEL = "downloads"
        private const val NOTIFICATION_ID = 0x444c
        /** Same bound as Android's dataSync limit: a lost stop cannot drain the battery. */
        private const val MAX_LOCK_MS = 6 * 60 * 60 * 1000L

        /** The running service, once started. Main thread only. */
        private var instance: DownloadService? = null

        /** What the notification should show; null once the queue is empty. Main thread only. */
        private var desired: Progress? = null

        /** Shows or updates the notification. Main thread only. */
        fun show(context: Context, done: Int, total: Int, title: String) {
            val progress = Progress(done, total, title)
            desired = progress
            val running = instance
            if (running != null) {
                running.post(progress)
            } else {
                try {
                    context.startForegroundService(Intent(context, DownloadService::class.java))
                } catch (_: RuntimeException) {
                    // Refused in the background: the downloads go on without it.
                }
            }
        }

        /** Downloads are queued or running. Main thread only. */
        val busy: Boolean get() = desired != null

        /** The queue is empty: the service stops. Main thread only. */
        fun hide() {
            desired = null
            instance?.stop()
        }
    }
}
