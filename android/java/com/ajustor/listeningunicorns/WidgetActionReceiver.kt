package com.ajustor.listeningunicorns

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Taps on the widget's buttons. Not exported: only the widget's own
 * PendingIntents (which run as this app) reach it, never another app.
 */
class WidgetActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (val action = intent.action) {
            PlayerWidget.ACTION_PREVIOUS, PlayerWidget.ACTION_TOGGLE, PlayerWidget.ACTION_NEXT ->
                PlaybackService.widgetCommand(context, action)
        }
    }
}
