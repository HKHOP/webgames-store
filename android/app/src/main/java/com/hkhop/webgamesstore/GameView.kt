package com.hkhop.webgamesstore

import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.Color
import android.os.Build
import android.view.Gravity
import android.view.ViewGroup
import android.view.WindowInsets
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.FrameLayout

/**
 * Full-screen in-app game browser.
 *
 * Game pages refuse framing (X-Frame-Options / CSP frame-ancestors), so the
 * store cannot show them in an iframe. This puts a top-level WebView over the
 * store, filling the window with no store chrome; a small floating close
 * button and the system Back button return to the store.
 */
object GameView {
  private var host: Activity? = null
  private var webView: WebView? = null
  private var closeButton: Button? = null

  val isOpen: Boolean
    get() = webView != null

  fun attach(activity: Activity) {
    host = activity
  }

  fun open(url: String) {
    val activity = host ?: return
    activity.runOnUiThread { openOnUi(activity, url) }
  }

  fun close() {
    val activity = host ?: return
    activity.runOnUiThread { closeOnUi() }
  }

  @SuppressLint("SetJavaScriptEnabled")
  private fun openOnUi(activity: Activity, url: String) {
    if (webView != null) closeOnUi()
    val container = activity.findViewById<ViewGroup>(android.R.id.content) ?: return

    val web = WebView(activity)
    with(web.settings) {
      javaScriptEnabled = true
      domStorageEnabled = true
      databaseEnabled = true
      mediaPlaybackRequiresUserGesture = false
      javaScriptCanOpenWindowsAutomatically = true
      setSupportZoom(false)
      builtInZoomControls = false
      displayZoomControls = false
      cacheMode = WebSettings.LOAD_DEFAULT
    }
    web.webViewClient = WebViewClient()
    web.setBackgroundColor(Color.WHITE)
    container.addView(
        web,
        FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))

    val density = activity.resources.displayMetrics.density
    val size = (44 * density).toInt()
    val topInset =
        if (Build.VERSION.SDK_INT >= 30) {
          activity.window.decorView.rootWindowInsets?.getInsets(
              WindowInsets.Type.statusBars() or WindowInsets.Type.displayCutout())?.top ?: 0
        } else {
          0
        }
    val button = Button(activity)
    button.text = "✕"
    button.textSize = 18f
    button.setTextColor(Color.WHITE)
    button.setBackgroundColor(Color.argb(120, 0, 0, 0))
    button.contentDescription = "Close game"
    button.setOnClickListener { closeOnUi() }
    container.addView(
        button,
        FrameLayout.LayoutParams(size, size, Gravity.TOP or Gravity.START).apply {
          topMargin = topInset + (10 * density).toInt()
          leftMargin = (10 * density).toInt()
        })

    web.loadUrl(url)
    webView = web
    closeButton = button
  }

  private fun closeOnUi() {
    webView?.let { web ->
      (web.parent as? ViewGroup)?.removeView(web)
      web.destroy()
    }
    webView = null
    closeButton?.let { button -> (button.parent as? ViewGroup)?.removeView(button) }
    closeButton = null
  }
}
