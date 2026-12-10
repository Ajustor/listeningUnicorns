package com.ajustor.listeningunicorns

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder

/**
 * "Now playing" foreground service: while music plays, Android keeps the
 * app running in the background instead of freezing it (which stopped the
 * music). Driven from the main thread by [show] and [hide]; holds no
 * reference to the activity.
 */
class PlaybackService : Service() {

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        instance = this
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Started with startForegroundService: startForeground comes first,
        // whatever was asked meanwhile.
        post(desired ?: "")
        if (desired == null) stop()
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    private fun post(title: String) {
        val manager = getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(CHANNEL) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "Lecture", NotificationManager.IMPORTANCE_LOW),
            )
        }
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MusicActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(title.ifEmpty { "Lecture en cours" })
            .setContentText("listeningUnicorns")
            .setContentIntent(open)
            .setOngoing(true)
            .setShowWhen(false)
            .build()
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
            } else {
                startForeground(ID, notification)
            }
        } catch (_: RuntimeException) {
            // Refused (background start rules): playback goes on without it.
            stop()
        }
    }

    private fun stop() {
        // Forgotten now, not at onDestroy: a show() right after starts a
        // fresh service instead of updating this stopping one.
        if (instance === this) instance = null
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    companion object {
        private const val CHANNEL = "playback"
        private const val ID = 0x4c55

        /** Main thread only. */
        private var instance: PlaybackService? = null

        /** What should be shown; null once playback stopped. Main thread only. */
        private var desired: String? = null

        /** Shows or updates the notification. Main thread only. */
        fun show(context: Context, title: String) {
            desired = title
            val running = instance
            if (running != null) {
                running.post(title)
            } else {
                try {
                    context.startForegroundService(Intent(context, PlaybackService::class.java))
                } catch (_: RuntimeException) {
                    // Refused in the background: playback goes on without it.
                }
            }
        }

        /** Main thread only. */
        fun hide() {
            desired = null
            instance?.stop()
        }
    }
}
