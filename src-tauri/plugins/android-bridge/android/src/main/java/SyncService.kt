package tech.autosync.bridge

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
import android.util.Log

/**
 * Foreground service with a permanent notification (Req 9.1). It starts the
 * sync core ([Core.start]) when the UI is not open, e.g. after a reboot
 * ([BootReceiver]) or when Android restarts the service (START_STICKY), and
 * keeps the process alive while the app is in the background.
 */
class SyncService : Service() {
    companion object {
        const val CHANNEL = "autosync_service"
        const val ID = 4782
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (Build.VERSION.SDK_INT >= 26) {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL, "Chạy nền", NotificationManager.IMPORTANCE_LOW).apply {
                    description = "Giữ AutoSync nhận clipboard và file khi không mở app"
                    setShowBadge(false)
                }
            )
        }
        val open = packageManager.getLaunchIntentForPackage(packageName)
        val pi = PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val builder = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(this, CHANNEL) else @Suppress("DEPRECATION") Notification.Builder(this)
        val n = builder
            .setSmallIcon(R.drawable.ic_autosync)
            .setContentTitle("AutoSync đang chạy")
            .setContentText("Sẵn sàng nhận clipboard và file từ máy đã ghép đôi")
            .setContentIntent(pi)
            .setOngoing(true)
            .build()
        try {
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
            } else {
                startForeground(ID, n)
            }
        } catch (e: IllegalStateException) {
            // Android 12+ refuses a foreground service started while the app is in
            // the background (e.g. a restart by the system) unless AutoSync may run
            // without battery limits. Run the core anyway; the UI starts the service
            // again when it opens.
            Log.w("AutoSync", "foreground service not allowed now: " + e.message)
            Core.start(this)
            stopSelf()
            return START_NOT_STICKY
        }
        // After a reboot or a restart by Android the core is not running yet.
        if (!Core.start(this) || !Core.backgroundEnabled()) {
            stopSelf()
            return START_NOT_STICKY
        }
        return START_STICKY
    }
}
