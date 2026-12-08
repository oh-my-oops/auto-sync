package tech.autosync.bridge

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log
import androidx.core.content.ContextCompat

/**
 * Starts [SyncService], and with it the sync core, after the phone boots and
 * after AutoSync was updated, so sync runs without opening the app.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        try {
            ContextCompat.startForegroundService(ctx, Intent(ctx, SyncService::class.java))
        } catch (e: Exception) {
            Log.w("AutoSync", "start service at boot: " + e.message)
        }
    }
}
