package com.ajustor.listeningunicorns

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import android.widget.Toast

/**
 * The outcome of an update's install session: shows the system's
 * confirmation when it needs one, says why it failed otherwise. On success
 * the app is replaced: nothing to do.
 */
class UpdateInstallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val confirm = confirmIntent(intent) ?: return
                try {
                    context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                } catch (_: Exception) {
                    report(context, "installateur indisponible")
                }
            }
            PackageInstaller.STATUS_SUCCESS -> {}
            // Cancelled by the user: « Installer » tries again.
            PackageInstaller.STATUS_FAILURE_ABORTED -> {}
            else -> report(
                context,
                when (status) {
                    PackageInstaller.STATUS_FAILURE_BLOCKED -> "installation bloquée par le système"
                    PackageInstaller.STATUS_FAILURE_CONFLICT -> "conflit avec la version installée (signature différente ?)"
                    PackageInstaller.STATUS_FAILURE_INCOMPATIBLE -> "version incompatible avec cet appareil"
                    PackageInstaller.STATUS_FAILURE_INVALID -> "fichier d'installation invalide"
                    PackageInstaller.STATUS_FAILURE_STORAGE -> "espace de stockage insuffisant"
                    else -> "installation impossible"
                },
            )
        }
    }

    @Suppress("DEPRECATION")
    private fun confirmIntent(intent: Intent): Intent? =
        if (Build.VERSION.SDK_INT >= 33) {
            intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
        } else {
            intent.getParcelableExtra(Intent.EXTRA_INTENT)
        }

    private fun report(context: Context, reason: String) {
        Toast.makeText(context, "Mise à jour : $reason", Toast.LENGTH_LONG).show()
    }
}
