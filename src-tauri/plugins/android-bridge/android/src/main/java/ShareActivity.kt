package tech.autosync.bridge

import android.app.Activity
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.OpenableColumns
import android.widget.Toast
import java.io.File
import java.util.UUID

/**
 * Invisible activity with two jobs:
 * - Share target (Req 9.2): copies the shared files into our cache (Rust needs
 *   real paths), stores them for the UI and opens the app's device picker.
 * - Tile helper: reads the clipboard while it has focus and asks Rust to send it.
 */
class ShareActivity : Activity() {
    companion object {
        const val ACTION_SEND_CLIPBOARD = "tech.autosync.SEND_CLIPBOARD"
        const val EXTRA_TILE_TOKEN = "tech.autosync.TILE_TOKEN"

        /**
         * This activity is exported (it is a share target), so any app can start it with
         * any action. Only our own tile knows this value; it changes with every process.
         */
        val tileToken: String = UUID.randomUUID().toString()

        /**
         * A share comes from another app, which picks the URIs: read other apps' content
         * and shared storage only, never something that resolves to our own files (the
         * device key lives there).
         */
        private fun isForeign(ctx: Context, uri: Uri): Boolean = try {
            when (uri.scheme) {
                "content" -> {
                    val owner = uri.authority?.let { ctx.packageManager.resolveContentProvider(it, 0) }
                    owner?.packageName != ctx.packageName
                }
                "file" -> uri.path?.let { File(it).canonicalPath.startsWith("/storage/") } == true
                else -> false
            }
        } catch (e: Exception) {
            false
        }

        fun copyToCache(ctx: Context, uris: List<Uri>, folder: String = "share"): List<String> {
            val root = File(ctx.cacheDir, folder)
            root.deleteRecursively()
            val dir = File(root, System.currentTimeMillis().toString()).apply { mkdirs() }
            val used = mutableSetOf<String>()
            return uris.filter { isForeign(ctx, it) }.mapIndexedNotNull { i, uri ->
                var name = displayName(ctx, uri) ?: "file-${i + 1}"
                name = name.replace('/', '_')
                if (!used.add(name)) name = "${i + 1}-$name"
                val out = File(dir, name)
                ctx.contentResolver.openInputStream(uri)?.use { input ->
                    out.outputStream().use { input.copyTo(it, 1 shl 16) }
                    out.absolutePath
                }
            }
        }

        private fun displayName(ctx: Context, uri: Uri): String? {
            if (uri.scheme == "file") return uri.lastPathSegment
            ctx.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (idx >= 0) return c.getString(idx)
                }
            }
            return null
        }
    }

    private val main = Handler(Looper.getMainLooper())
    private var clipDone = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        when (intent?.action) {
            ACTION_SEND_CLIPBOARD -> if (fromTile()) main.postDelayed({ finish() }, 3000) else finish()
            Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE -> handleShare(intent)
            else -> finish()
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || clipDone || intent?.action != ACTION_SEND_CLIPBOARD || !fromTile()) return
        clipDone = true
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val json = try { AutoSyncPlugin.clipToJson(this, cm.primaryClip) } catch (e: Exception) { null }
        if (json == null || json.getString("kind") == "none") {
            Toast.makeText(this, "Clipboard đang trống", Toast.LENGTH_SHORT).show()
            finish()
            return
        }
        AutoSyncPlugin.captured = Pair(System.currentTimeMillis(), json)
        if (!AutoSyncPlugin.running) {
            Toast.makeText(this, "Mở AutoSync một lần để bắt đầu", Toast.LENGTH_SHORT).show()
            finish()
            return
        }
        AutoSyncPlugin.sendClip = true
        Toast.makeText(this, "Đang gửi clipboard…", Toast.LENGTH_SHORT).show()
        // Stay focused briefly so Rust can still read the live clipboard.
        main.postDelayed({ finish() }, 1200)
    }

    private fun fromTile(): Boolean = try {
        intent?.getStringExtra(EXTRA_TILE_TOKEN) == tileToken
    } catch (e: Exception) {
        false
    }

    private fun handleShare(intent: Intent) {
        val uris = mutableListOf<Uri>()
        if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
            val list = if (Build.VERSION.SDK_INT >= 33) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
            else @Suppress("DEPRECATION") intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)
            list?.let { uris.addAll(it) }
        } else {
            val u = if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            else @Suppress("DEPRECATION") intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
            u?.let { uris.add(it) }
        }
        val text = if (uris.isEmpty()) intent.getStringExtra(Intent.EXTRA_TEXT) else null
        if (uris.isEmpty() && text.isNullOrEmpty()) {
            finish()
            return
        }
        if (uris.isNotEmpty()) Toast.makeText(this, "Đang chuẩn bị ${uris.size} file…", Toast.LENGTH_SHORT).show()
        val app = applicationContext
        Thread {
            val paths = try { copyToCache(app, uris) } catch (e: Exception) { emptyList() }
            AutoSyncPlugin.pendingShare = PendingShare(paths, text)
            main.post {
                packageManager.getLaunchIntentForPackage(packageName)?.let {
                    it.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)
                    startActivity(it)
                }
                finish()
            }
        }.start()
    }
}
