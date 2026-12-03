package tech.autosync.bridge

import android.Manifest
import android.app.Activity
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Base64
import android.view.View
import android.webkit.WebView
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** What a share from another app handed us; files are already copied to our cache. */
data class PendingShare(val paths: List<String>, val text: String?)

/**
 * Bridge between the Rust core and Android. Rust calls the commands below
 * (no JS involved) and polls [poll] for things that happened on the Java side:
 * the app came to the foreground, the tile asked to send the clipboard, or a
 * share arrived.
 */
@TauriPlugin
class AutoSyncPlugin(private val activity: Activity) : Plugin(activity) {
    companion object {
        @Volatile var resumed = false
        @Volatile var sendClip = false
        @Volatile var pendingShare: PendingShare? = null
        /** Clipboard read by [ShareActivity] while it had focus (Android 10+ blocks background reads). */
        @Volatile var captured: Pair<Long, JSObject>? = null
        @Volatile var running = false
        private var multicastLock: WifiManager.MulticastLock? = null
        private var wifiLock: WifiManager.WifiLock? = null

        fun clipToJson(ctx: Context, clip: ClipData?): JSObject {
            val out = JSObject()
            if (clip == null || clip.itemCount == 0) {
                out.put("kind", "none")
                return out
            }
            val item = clip.getItemAt(0)
            val desc = clip.description
            val uri = item.uri
            if (uri != null && (0 until desc.mimeTypeCount).any { desc.getMimeType(it).startsWith("image/") }) {
                val bmp = ctx.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it) }
                if (bmp != null) {
                    val png = ByteArrayOutputStream()
                    bmp.compress(Bitmap.CompressFormat.PNG, 100, png)
                    out.put("kind", "image")
                    out.put("png", Base64.encodeToString(png.toByteArray(), Base64.NO_WRAP))
                    out.put("width", bmp.width)
                    out.put("height", bmp.height)
                    return out
                }
            }
            val text = item.coerceToText(ctx)?.toString()
            if (text.isNullOrEmpty()) {
                out.put("kind", "none")
            } else {
                out.put("kind", "text")
                out.put("text", text)
            }
            return out
        }
    }

    private val main = Handler(Looper.getMainLooper())

    override fun load(webView: WebView) {
        running = true
        // Edge-to-edge is enforced on Android 15+: keep the UI clear of the system bars.
        val root = webView.parent as? View ?: webView
        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime())
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsetsCompat.CONSUMED
        }
        root.setBackgroundColor(0xFF0B1120.toInt())
        ViewCompat.requestApplyInsets(root)

        // mDNS and UDP broadcast are filtered by the Wi-Fi driver without these locks.
        val wifi = activity.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        if (multicastLock == null) {
            multicastLock = wifi.createMulticastLock("autosync-mdns").apply { setReferenceCounted(false); acquire() }
        }
        if (wifiLock == null) {
            @Suppress("DEPRECATION")
            wifiLock = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "autosync").apply { setReferenceCounted(false); acquire() }
        }

        val wanted = mutableListOf<String>()
        if (Build.VERSION.SDK_INT >= 33) wanted.add(Manifest.permission.POST_NOTIFICATIONS)
        if (Build.VERSION.SDK_INT <= 29) wanted.add(Manifest.permission.WRITE_EXTERNAL_STORAGE)
        // Android 17 local network protection: without it LAN sends fail with EPERM.
        if (Build.VERSION.SDK_INT >= 37) wanted.add("android.permission.ACCESS_LOCAL_NETWORK")
        val missing = wanted.filter { ContextCompat.checkSelfPermission(activity, it) != PackageManager.PERMISSION_GRANTED }
        if (missing.isNotEmpty()) ActivityCompat.requestPermissions(activity, missing.toTypedArray(), 4782)
        markResumedSoon()
    }

    override fun onResume() {
        markResumedSoon()
    }

    /** Clipboard reads only work once the window has focus, a moment after onResume. */
    private fun markResumedSoon() {
        main.postDelayed({ resumed = true }, 500)
    }

    private fun onMain(block: () -> JSObject): JSObject {
        if (Looper.myLooper() == Looper.getMainLooper()) return block()
        var result = JSObject()
        var error: Exception? = null
        val done = CountDownLatch(1)
        main.post {
            try { result = block() } catch (e: Exception) { error = e }
            done.countDown()
        }
        done.await(3, TimeUnit.SECONDS)
        error?.let { throw it }
        return result
    }

    @Command
    fun deviceInfo(invoke: Invoke) {
        val out = JSObject()
        val model = Build.MODEL ?: "Android"
        out.put("model", if (model.startsWith(Build.MANUFACTURER ?: "", true)) model else "${Build.MANUFACTURER} $model")
        invoke.resolve(out)
    }

    @Command
    fun readClipboard(invoke: Invoke) {
        try {
            val out = onMain {
                val cm = activity.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                clipToJson(activity, cm.primaryClip)
            }
            val cap = captured
            if (out.getString("kind") == "none" && cap != null && System.currentTimeMillis() - cap.first < 10_000) {
                invoke.resolve(cap.second)
            } else {
                invoke.resolve(out)
            }
        } catch (e: Exception) {
            invoke.reject("clipboard read failed: ${e.message}")
        }
    }

    @Command
    fun writeClipboard(invoke: Invoke) {
        try {
            val args = invoke.getArgs()
            onMain {
                val cm = activity.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                val clip = when (args.getString("kind")) {
                    "image" -> {
                        val bytes = Base64.decode(args.getString("png"), Base64.DEFAULT)
                        val dir = File(activity.cacheDir, "clip").apply { mkdirs() }
                        dir.listFiles()?.forEach { it.delete() }
                        val f = File(dir, "clip-${System.currentTimeMillis()}.png")
                        f.writeBytes(bytes)
                        val uri: Uri = FileProvider.getUriForFile(activity, activity.packageName + ".fileprovider", f)
                        ClipData.newUri(activity.contentResolver, "AutoSync", uri)
                    }
                    else -> ClipData.newPlainText("AutoSync", args.getString("text") ?: "")
                }
                cm.setPrimaryClip(clip)
                JSObject()
            }
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("clipboard write failed: ${e.message}")
        }
    }

    /** Events since the last call; Rust polls this a few times per second. */
    @Command
    fun poll(invoke: Invoke) {
        val out = JSObject()
        out.put("resumed", resumed)
        out.put("sendClip", sendClip)
        out.put("share", pendingShare != null)
        resumed = false
        sendClip = false
        invoke.resolve(out)
    }

    @Command
    fun takeShare(invoke: Invoke) {
        val s = pendingShare
        pendingShare = null
        val out = JSObject()
        if (s != null) {
            val arr = JSArray()
            s.paths.forEach { arr.put(it) }
            out.put("paths", arr)
            if (s.text != null) out.put("text", s.text)
            out.put("some", true)
        } else {
            out.put("some", false)
        }
        invoke.resolve(out)
    }

    @Command
    fun setService(invoke: Invoke) {
        val enabled = invoke.getArgs().getBoolean("enabled", true)
        val ctx = activity.applicationContext
        val intent = Intent(ctx, SyncService::class.java)
        try {
            if (enabled) ContextCompat.startForegroundService(ctx, intent) else ctx.stopService(intent)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("service: ${e.message}")
        }
    }

    /** GET over HTTPS (redirects followed), for the update manifest. */
    @Command
    fun fetchText(invoke: Invoke) {
        val url = invoke.getArgs().getString("url") ?: return invoke.reject("url missing")
        Thread {
            try {
                val text = download(url).inputStream.use { it.readBytes().toString(Charsets.UTF_8) }
                invoke.resolve(JSObject().put("text", text))
            } catch (e: Exception) {
                invoke.reject("download failed: ${e.message}")
            }
        }.start()
    }

    /**
     * Update: downloads the APK and opens Android's installer, which asks the user.
     * Android installs it only if it is signed with the same key as this app.
     * Without "install unknown apps" for AutoSync, opens that setting instead.
     */
    @Command
    fun installApk(invoke: Invoke) {
        val url = invoke.getArgs().getString("url") ?: return invoke.reject("url missing")
        if (Build.VERSION.SDK_INT >= 26 && !activity.packageManager.canRequestPackageInstalls()) {
            activity.startActivity(
                Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + activity.packageName))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            )
            invoke.resolve(JSObject().put("needsPermission", true))
            return
        }
        Thread {
            try {
                val dir = File(activity.cacheDir, "updates").apply { mkdirs() }
                val f = File(dir, "AutoSync.apk")
                download(url).inputStream.use { input -> f.outputStream().use { input.copyTo(it) } }
                val uri = FileProvider.getUriForFile(activity, activity.packageName + ".fileprovider", f)
                activity.startActivity(
                    Intent(Intent.ACTION_VIEW)
                        .setDataAndType(uri, "application/vnd.android.package-archive")
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
                )
                invoke.resolve(JSObject().put("needsPermission", false))
            } catch (e: Exception) {
                invoke.reject("update download failed: ${e.message}")
            }
        }.start()
    }

    private fun download(url: String): HttpURLConnection {
        val c = URL(url).openConnection() as HttpURLConnection
        c.connectTimeout = 15_000
        c.readTimeout = 60_000
        if (c.responseCode != 200) throw Exception("HTTP ${c.responseCode}")
        return c
    }

    /** In-app file picker: copies the picked documents to the cache so Rust gets real paths. */
    @Command
    fun pickFiles(invoke: Invoke) {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType("*/*")
            .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        startActivityForResult(invoke, intent, "onPicked")
    }

    @ActivityCallback
    fun onPicked(invoke: Invoke, result: ActivityResult) {
        val data = result.data
        val uris = mutableListOf<Uri>()
        if (result.resultCode == Activity.RESULT_OK && data != null) {
            val clip = data.clipData
            if (clip != null) for (i in 0 until clip.itemCount) uris.add(clip.getItemAt(i).uri)
            else data.data?.let { uris.add(it) }
        }
        val ctx = activity.applicationContext
        Thread {
            val out = JSObject()
            val arr = JSArray()
            try {
                ShareActivity.copyToCache(ctx, uris, "picked").forEach { arr.put(it) }
            } catch (e: Exception) {
                invoke.reject("copy failed: " + e.message)
                return@Thread
            }
            out.put("paths", arr)
            invoke.resolve(out)
        }.start()
    }
}
