package tech.autosync.app

import android.os.Bundle
import androidx.activity.enableEdgeToEdge
import tech.autosync.bridge.Core

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    // The sync core runs on its own (it may already run in SyncService); the UI attaches to it.
    Core.start(this)
    super.onCreate(savedInstanceState)
  }
}
