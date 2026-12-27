package com.hkhop.webgamesstore

import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Color
import android.os.Build
import android.os.Message
import android.view.ViewGroup
import android.webkit.WebChromeClient
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import org.json.JSONObject
import java.io.File
import java.net.URLDecoder
import java.nio.charset.StandardCharsets

/**
 * Full-screen game WebViews.
 *
 * Game pages refuse framing (X-Frame-Options / CSP frame-ancestors), so the
 * store cannot show them in an iframe. [open] is the legacy in-store overlay
 * (kept as a fallback); installed games normally run in their own
 * [GameActivity] task (store Play button or home-screen shortcut). Both use
 * [create], which configures the WebView and injects the game's catalog
 * extensions (see [ExtensionRuntime]).
 *
 * The WebView renderer is a separate Chromium process that Android kills
 * under memory pressure for heavy WebGL/WASM games; `onRenderProcessGone`
 * reloads the page instead of leaving a dead view behind.
 */
object GameView {
  private var host: Activity? = null
  private var webView: WebView? = null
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
  fun create(activity: Activity, url: String, extensions: List<ExtensionRuntime.Loaded>): WebView {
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
      @Suppress("DEPRECATION")
      if (Build.VERSION.SDK_INT >= 29) {
        offscreenPreRaster = true
      }
    }
    web.webViewClient = GameClient(extensions)
    web.webChromeClient =
        object : WebChromeClient() {
          // window.open popups load in this same view instead of spawning a
          // second renderer (heavy games already strain the memory budget).
          override fun onCreateWindow(
              view: WebView,
              isDialog: Boolean,
              isUserGesture: Boolean,
              resultMsg: Message,
          ): Boolean {
            val transport = resultMsg.obj as? WebView.WebViewTransport ?: return false
            transport.webView = view
            resultMsg.sendToTarget()
            return true
          }
        }
    web.setBackgroundColor(Color.WHITE)
    if (url.isNotEmpty()) web.loadUrl(url)
    return web
  }

  private fun openOnUi(activity: Activity, url: String) {
    if (webView != null) closeOnUi()
    val container = activity.findViewById<ViewGroup>(android.R.id.content) ?: return
    val web = create(activity, url, emptyList())
    container.addView(
        web,
        FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))

    // No close cross here either: the fallback overlay exits with the
    // system Back button (handled in MainActivity).
    webView = web
  }

  private fun closeOnUi() {
    webView?.let { web ->
      (web.parent as? ViewGroup)?.removeView(web)
      web.destroy()
    }
    webView = null
  }
}

private class GameClient(private val extensions: List<ExtensionRuntime.Loaded>) : WebViewClient() {
  private val injected = HashSet<String>()

  override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
    injected.clear()
    if (extensions.isEmpty()) return
    for (loaded in extensions) {
      if (!ExtensionRuntime.matchesAny(loaded, url)) continue
      if (!injected.add(loaded.id)) continue
      view.evaluateJavascript(ExtensionRuntime.shimScript(loaded), null)
      for (script in loaded.scripts) {
        if (!script.matches.any { ExtensionRuntime.urlMatches(it, url) }) continue
        for (css in script.css) {
          val file = File(loaded.dir, css)
          if (file.isFile) {
            val cssText = JSONObject.quote(file.readText())
            view.evaluateJavascript(
                "(function(){try{var s=document.createElement('style');s.textContent=$cssText;" +
                    "(document.head||document.documentElement).appendChild(s);}catch(e){}})();",
                null)
          }
        }
        for (js in script.js) {
          val file = File(loaded.dir, js)
          if (file.isFile) {
            val code = file.readText()
            view.evaluateJavascript("(function(){try{\n$code\n}catch(e){console.error(e)}})();", null)
          }
        }
      }
    }
  }

  /** Serves `chrome.runtime.getURL()` resources (`wgs-ext://<id>/<path>`). */
  override fun shouldInterceptRequest(view: WebView, url: String): WebResourceResponse? {
    if (!url.startsWith("wgs-ext://")) return null
    val rest = url.removePrefix("wgs-ext://")
    val slash = rest.indexOf('/')
    if (slash < 0) return null
    val extId = rest.substring(0, slash)
    val loaded = extensions.firstOrNull { it.id == extId } ?: return null
    val path = URLDecoder.decode(rest.substring(slash + 1), StandardCharsets.UTF_8.name())
    val file = File(loaded.dir, path)
    val base = loaded.dir.canonicalPath
    if (!file.canonicalPath.startsWith(base + File.separator) || !file.isFile) return null
    return WebResourceResponse(
        ExtensionRuntime.mimeFor(path), "UTF-8", file.inputStream())
  }

  // Heavy games get their renderer killed under memory pressure; reload the
  // page rather than leaving a blank/dead view (the Android twin of iOS
  // WebKit's webContentProcessDidTerminate).
  override fun onRenderProcessGone(view: WebView, detail: android.webkit.RenderProcessGoneDetail): Boolean {
    view.reload()
    return true
  }
}
