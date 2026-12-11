package com.ajustor.listeningunicorns

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.util.Log
import android.view.View
import android.widget.RemoteViews

/**
 * Home-screen widget: the playing track and its previous, play/pause and
 * next buttons. Fed by [PlaybackService]; with nothing playing (or the app
 * closed) it reads "Rien en lecture" and a tap opens the app.
 */
class PlayerWidget : AppWidgetProvider() {

    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
        // A widget just placed, or the launcher asking again: show what this
        // process knows, nothing playing otherwise.
        PlaybackService.refreshWidget(context)
    }

    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            ACTION_PREVIOUS, ACTION_TOGGLE, ACTION_NEXT ->
                PlaybackService.widgetCommand(context, intent.action!!)
            else -> super.onReceive(context, intent)
        }
    }

    companion object {
        private const val TAG = "PlayerWidget"
        const val ACTION_PREVIOUS = "com.ajustor.listeningunicorns.WIDGET_PREVIOUS"
        const val ACTION_TOGGLE = "com.ajustor.listeningunicorns.WIDGET_TOGGLE"
        const val ACTION_NEXT = "com.ajustor.listeningunicorns.WIDGET_NEXT"

        /** Long side of the cover sent to the launcher, in pixels. */
        private const val COVER_PX = 192

        /** Last cover sent and its scaled copy: scaled once per track. */
        private var coverSource: Bitmap? = null
        private var coverScaled: Bitmap? = null

        /**
         * Shows [title] by [artist] (playing or paused) on every placed
         * widget; a null [title] shows nothing playing. Main thread only.
         */
        fun update(context: Context, title: String?, artist: String, playing: Boolean, cover: Bitmap?) {
            val manager = AppWidgetManager.getInstance(context) ?: return
            val component = ComponentName(context, PlayerWidget::class.java)
            val ids = try {
                manager.getAppWidgetIds(component)
            } catch (e: RuntimeException) {
                Log.w(TAG, "widget ids unavailable", e)
                return
            }
            if (ids.isEmpty()) return
            val views = RemoteViews(context.packageName, res(context, "widget_player", "layout"))
            val open = PendingIntent.getActivity(
                context,
                10,
                Intent(context, MusicActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            views.setOnClickPendingIntent(res(context, "widget_root", "id"), open)
            if (title == null) {
                views.setTextViewText(res(context, "widget_title", "id"), "Rien en lecture")
                views.setTextViewText(res(context, "widget_artist", "id"), "listeningUnicorns")
                views.setImageViewResource(res(context, "widget_cover", "id"), res(context, "ic_launcher", "mipmap"))
                for (id in intArrayOf(res(context, "widget_previous", "id"), res(context, "widget_toggle", "id"), res(context, "widget_next", "id"))) {
                    views.setViewVisibility(id, View.GONE)
                }
                coverSource = null
                coverScaled = null
            } else {
                views.setTextViewText(res(context, "widget_title", "id"), title.ifEmpty { "Lecture en cours" })
                views.setTextViewText(res(context, "widget_artist", "id"), artist)
                val scaled = scaledCover(cover)
                if (scaled != null) {
                    views.setImageViewBitmap(res(context, "widget_cover", "id"), scaled)
                } else {
                    views.setImageViewResource(res(context, "widget_cover", "id"), res(context, "ic_launcher", "mipmap"))
                }
                views.setImageViewResource(
                    res(context, "widget_toggle", "id"),
                    if (playing) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play,
                )
                for ((id, action, request) in listOf(
                    Triple(res(context, "widget_previous", "id"), ACTION_PREVIOUS, 11),
                    Triple(res(context, "widget_toggle", "id"), ACTION_TOGGLE, 12),
                    Triple(res(context, "widget_next", "id"), ACTION_NEXT, 13),
                )) {
                    views.setViewVisibility(id, View.VISIBLE)
                    views.setOnClickPendingIntent(id, broadcast(context, action, request))
                }
            }
            try {
                manager.updateAppWidget(component, views)
            } catch (e: RuntimeException) {
                Log.w(TAG, "widget update refused", e)
            }
        }

        /**
         * Id of the resource [name] of [type]: the build links resources
         * after compiling Kotlin, so there is no generated R class.
         */
        private fun res(context: Context, name: String, type: String): Int =
            context.resources.getIdentifier(name, type, context.packageName)

        private fun broadcast(context: Context, action: String, request: Int) =
            PendingIntent.getBroadcast(
                context,
                request,
                Intent(context, PlayerWidget::class.java).setAction(action),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )

        private fun scaledCover(cover: Bitmap?): Bitmap? {
            if (cover == null) return null
            if (cover === coverSource) return coverScaled
            val long = maxOf(cover.width, cover.height)
            val scaled = if (long <= COVER_PX) {
                cover
            } else {
                Bitmap.createScaledBitmap(
                    cover,
                    (cover.width * COVER_PX / long).coerceAtLeast(1),
                    (cover.height * COVER_PX / long).coerceAtLeast(1),
                    true,
                )
            }
            coverSource = cover
            coverScaled = scaled
            return scaled
        }
    }
}
