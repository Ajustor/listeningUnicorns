package com.ajustor.listeningunicorns

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.os.Build
import android.os.IBinder

/**
 * Keeps the process alive while tracks download, with an ongoing
 * notification ("Téléchargement n/total · titre") and a "Annuler tout"
 * action. It never holds the activity: MusicActivity starts and updates it
 * through intents, and the cancel action comes back here through a
 * PendingIntent, so it works with the activity in the background.
 */
class DownloadService : Service() {
    /** A notification is up (this instance went through startForeground). */
    private var active = false

    override fun onBind(intent: Intent?): IBinder? = null

    /** Android 15 time limit for dataSync services: give up, never crash. */
    override fun onTimeout(startId: Int, fgsType: Int) {
        stopSelf()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_CANCEL -> {
                try {
                    MusicActivity.nativeCancelAll()
                } catch (_: UnsatisfiedLinkError) {
                    // The native library is not loaded: nothing is downloading.
                }
                // Started by the notification alone (no batch here): do not linger.
                if (!active) stopSelf()
            }
            ACTION_STOP -> {
                // Started with startForegroundService: startForeground must come
                // first, even though we stop right after.
                show(0, 0, "")
                stopForeground(STOP_FOREGROUND_REMOVE)
                active = false
                stopSelf()
            }
            ACTION_UPDATE -> show(
                intent.getIntExtra(EXTRA_DONE, 0),
                intent.getIntExtra(EXTRA_TOTAL, 0),
                intent.getStringExtra(EXTRA_TITLE) ?: "",
            )
            else -> show(0, 0, "")
        }
        return START_NOT_STICKY
    }

    private fun show(done: Int, total: Int, title: String) {
        val manager = getSystemService(NOTIFICATION_SERVICE) as NotificationManager
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, "Téléchargements", NotificationManager.IMPORTANCE_LOW),
        )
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
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
        active = true
    }

    companion object {
        const val ACTION_UPDATE = "com.ajustor.listeningunicorns.DOWNLOADS_UPDATE"
        const val ACTION_CANCEL = "com.ajustor.listeningunicorns.DOWNLOADS_CANCEL"
        const val ACTION_STOP = "com.ajustor.listeningunicorns.DOWNLOADS_STOP"
        const val EXTRA_DONE = "done"
        const val EXTRA_TOTAL = "total"
        const val EXTRA_TITLE = "title"
        private const val CHANNEL = "downloads"
        private const val NOTIFICATION_ID = 0x444c
    }
}
