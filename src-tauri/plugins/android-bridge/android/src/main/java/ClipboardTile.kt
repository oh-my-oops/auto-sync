package tech.autosync.bridge

import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.Intent
import android.os.Build
import android.service.quicksettings.TileService

/**
 * Quick Settings tile "Gửi clipboard" (Req 9.3). Android 10+ only lets an app
 * with a focused window read the clipboard, so the tile opens the invisible
 * [ShareActivity] for a moment; it reads the clipboard and asks Rust to send it.
 */
class ClipboardTile : TileService() {
    @SuppressLint("StartActivityAndCollapseDeprecated")
    override fun onClick() {
        val intent = Intent(this, ShareActivity::class.java)
            .setAction(ShareActivity.ACTION_SEND_CLIPBOARD)
            .putExtra(ShareActivity.EXTRA_TILE_TOKEN, ShareActivity.tileToken)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Build.VERSION.SDK_INT >= 34) {
            val pi = PendingIntent.getActivity(this, 1, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            startActivityAndCollapse(pi)
        } else {
            @Suppress("DEPRECATION")
            startActivityAndCollapse(intent)
        }
    }
}
