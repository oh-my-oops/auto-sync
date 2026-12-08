package tech.autosync.bridge

import android.annotation.SuppressLint
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import android.util.Base64
import android.util.Log
import androidx.core.content.FileProvider
import org.json.JSONObject
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * The sync core (Rust) runs in the app process on its own, not inside the UI:
 * [SyncService], [MainActivity] and [ShareActivity] call [start], which loads
 * the native library and starts the core once. So it runs after a reboot, with
 * the app swiped away, and when Android restarts the service; the UI attaches
 * to the running core when it opens.
 *
 * Rust calls the @JvmStatic methods below (clipboard, notifications) over JNI.
 */
object Core {
    private const val TAG = "AutoSync"
    private const val EVENTS = "autosync_events"

    @Volatile var started = false
        private set

    /** Clipboard read by [ShareActivity] while it had focus (Android 10+ blocks background reads). */
    @Volatile var captured: Pair<Long, String>? = null

    @SuppressLint("StaticFieldLeak") // the application context lives as long as the process
    private var app: Context? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private val main = Handler(Looper.getMainLooper())
    private val nextId = AtomicInteger(1000)

    @JvmStatic private external fun nativeStart(dataDir: String): String?
    @JvmStatic private external fun nativeSendClipboard()
    @JvmStatic private external fun nativeBackgroundEnabled(): Boolean

    /** Starts the core once per process. `false`: it could not start (logged). */
    @Synchronized
    fun start(ctx: Context): Boolean {
        if (started) return true
        val c = ctx.applicationContext
        app = c
        // mDNS and UDP broadcast are filtered by the Wi-Fi driver without these locks.
        val wifi = c.getSystemService(Context.WIFI_SERVICE) as WifiManager
        if (multicastLock == null) {
            multicastLock = wifi.createMulticastLock("autosync-mdns").apply { setReferenceCounted(false); acquire() }
        }
        if (wifiLock == null) {
            @Suppress("DEPRECATION")
            wifiLock = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "autosync").apply { setReferenceCounted(false); acquire() }
        }
        return try {
            System.loadLibrary("autosync_app_lib")
            val err = nativeStart(c.dataDir.absolutePath)
            if (err != null) Log.e(TAG, "core: $err")
            started = err == null
            started
        } catch (e: Throwable) {
            Log.e(TAG, "core", e)
            false
        }
    }

    /** "Chạy nền" setting (the core must be started). */
    fun backgroundEnabled(): Boolean = started && nativeBackgroundEnabled()

    /** Reads the clipboard and sends it to every paired device (Quick Settings tile). */
    fun sendClipboard(json: String) {
        captured = Pair(System.currentTimeMillis(), json)
        if (started) nativeSendClipboard()
    }

    /** Android shows this app's notifications and keeps it running without battery limits. */
    fun ignoresBatteryOptimizations(ctx: Context): Boolean {
        if (Build.VERSION.SDK_INT < 23) return true
        val pm = ctx.getSystemService(Context.POWER_SERVICE) as PowerManager
        return pm.isIgnoringBatteryOptimizations(ctx.packageName)
    }

    /** Asks Android to let AutoSync run without battery limits (system dialog). */
    @SuppressLint("BatteryLife") // a sync server for the user's own devices has to stay reachable
    fun askIgnoreBatteryOptimizations(activity: Activity) {
        if (ignoresBatteryOptimizations(activity)) return
        try {
            activity.startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:" + activity.packageName)))
        } catch (e: Exception) {
            activity.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
        }
    }

    private fun <T> onMain(block: () -> T): T {
        if (Looper.myLooper() == Looper.getMainLooper()) return block()
        var result: Result<T>? = null
        val done = CountDownLatch(1)
        main.post {
            result = runCatching(block)
            done.countDown()
        }
        if (!done.await(3, TimeUnit.SECONDS)) throw IllegalStateException("main thread busy")
        return result!!.getOrThrow()
    }

    // ---- called from Rust ----

    /** JSON like [AutoSyncPlugin.clipToJson]: `{"kind":"none"}` when nothing can be read. */
    @JvmStatic
    fun readClipboard(): String {
        val c = app ?: return """{"kind":"none"}"""
        val live = try {
            onMain {
                val cm = c.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                AutoSyncPlugin.clipToJson(c, cm.primaryClip).toString()
            }
        } catch (e: Exception) {
            """{"kind":"none"}"""
        }
        val cap = captured
        val none = JSONObject(live).optString("kind") == "none"
        return if (none && cap != null && System.currentTimeMillis() - cap.first < 10_000) cap.second else live
    }

    @JvmStatic
    fun writeClipboard(json: String) {
        val c = app ?: return
        val args = JSONObject(json)
        onMain {
            val cm = c.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            val clip = when (args.optString("kind")) {
                "image" -> {
                    val bytes = Base64.decode(args.getString("png"), Base64.DEFAULT)
                    val dir = File(c.cacheDir, "clip").apply { mkdirs() }
                    dir.listFiles()?.forEach { it.delete() }
                    val f = File(dir, "clip-${System.currentTimeMillis()}.png")
                    f.writeBytes(bytes)
                    val uri: Uri = FileProvider.getUriForFile(c, c.packageName + ".fileprovider", f)
                    ClipData.newUri(c.contentResolver, "AutoSync", uri)
                }
                else -> ClipData.newPlainText("AutoSync", args.optString("text"))
            }
            cm.setPrimaryClip(clip)
        }
    }

    /** A notification that opens the app when tapped. */
    @JvmStatic
    fun notify(title: String, body: String) {
        val c = app ?: return
        val nm = c.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (Build.VERSION.SDK_INT >= 26) {
            nm.createNotificationChannel(NotificationChannel(EVENTS, "Clipboard, file và ghép đôi", NotificationManager.IMPORTANCE_DEFAULT))
        }
        val open = c.packageManager.getLaunchIntentForPackage(c.packageName)
            ?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)
        val pi = PendingIntent.getActivity(c, 2, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val builder = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(c, EVENTS) else @Suppress("DEPRECATION") Notification.Builder(c)
        val n = builder
            .setSmallIcon(R.drawable.ic_autosync)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(Notification.BigTextStyle().bigText(body))
            .setContentIntent(pi)
            .setAutoCancel(true)
            .build()
        try {
            nm.notify(nextId.incrementAndGet(), n)
        } catch (e: SecurityException) {
            Log.w(TAG, "notification not allowed")
        }
    }
}
