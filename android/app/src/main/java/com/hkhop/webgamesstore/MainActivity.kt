package com.hkhop.webgamesstore

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import android.view.ViewGroup
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient

/**
 * The store shell: a full-window WebView showing the shared UI from assets/ui
 * (copied from the repository's ui/ folder at build time) with the Kotlin
 * backend exposed to it as `window.WGSAndroid`.
 */
class MainActivity : Activity() {
  private lateinit var webView: WebView
  private lateinit var backend: StoreBackend

  @SuppressLint("SetJavaScriptEnabled", "AddJavascriptInterface")
  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    backend = StoreBackend(this)
    DownloadTracker.attach(this)
    GameView.attach(this)

    webView = WebView(this).apply {
      setBackgroundColor(Color.parseColor("#07060e"))
      settings.javaScriptEnabled = true
      settings.domStorageEnabled = true
      settings.allowFileAccess = true
      settings.mediaPlaybackRequiresUserGesture = false
      settings.setSupportZoom(false)
      settings.builtInZoomControls = false
      settings.displayZoomControls = false
      settings.cacheMode = WebSettings.LOAD_DEFAULT
      webViewClient = WebViewClient()
      addJavascriptInterface(Bridge(backend), "WGSAndroid")
    }
    // Backend progress (extension downloads, APK updates) is pushed into
    // the page as window.__wgsProgress, which ui/bridge.js routes to the
    // same handlers Tauri's store-progress events use.
    backend.progressSink = { event ->
      runOnUiThread {
        if (isFinishing || isDestroyed) return@runOnUiThread
        try {
          webView.evaluateJavascript("window.__wgsProgress && window.__wgsProgress(${event})", null)
        } catch (_: Exception) {}
      }
    }
    backend.catalogEnrichedSink = {
      runOnUiThread {
        if (isFinishing || isDestroyed) return@runOnUiThread
        try {
          webView.evaluateJavascript("window.__wgsEvent && window.__wgsEvent('catalog-enriched', null)", null)
        } catch (_: Exception) {}
      }
    }

    setContentView(
        webView, ViewGroup.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    if (savedInstanceState == null) {
      webView.loadUrl("file:///android_asset/ui/index.html")
    }
  }

  override fun onStart() {
    super.onStart()
    // Returning to the store cancels any pending background auto-close.
    DownloadTracker.onStoreVisible()
  }

  override fun onStop() {
    DownloadTracker.onStoreHidden(this)
    super.onStop()
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    setIntent(intent)
    DownloadTracker.onStoreVisible()
  }

  @Deprecated("Deprecated in Java")
  override fun onBackPressed() {
    if (GameView.isOpen) {
      GameView.close()
      return
    }
    if (DownloadTracker.markBackgroundClosed()) {
      // Closing the store while downloads are running keeps it alive in the
      // background; the task is removed automatically once they finish unless
      // the user reopens it first.
      moveTaskToBack(true)
      return
    }
    super.onBackPressed()
  }

  /** Called by [DownloadTracker] when the last background download finished. */
  fun closeAfterBackgroundDownloads() {
    if (isFinishing || isDestroyed) return
    if (RunningGames.ids().isNotEmpty()) {
      // Never take a running game down with the store task.
      finish()
    } else {
      finishAndRemoveTask()
    }
  }

  override fun onDestroy() {
    DownloadTracker.detach(this)
    backend.progressSink = null
    backend.catalogEnrichedSink = null
    GameView.close()
    super.onDestroy()
  }
}
