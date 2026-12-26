package com.hkhop.webgamesstore

import android.webkit.JavascriptInterface
import org.json.JSONObject

/**
 * The `window.WGSAndroid` object the shared UI calls. `invoke` runs a backend
 * command and returns a JSON envelope: `{ "ok": true, "value": ... }` or
 * `{ "ok": false, "error": "..." }`.
 */
class Bridge(private val backend: StoreBackend) {
  @JavascriptInterface
  fun invoke(command: String, argsJson: String): String {
    return try {
      val args = if (argsJson.isBlank()) JSONObject() else JSONObject(argsJson)
      val value = backend.handle(command, args)
      JSONObject().put("ok", true).put("value", value ?: JSONObject.NULL).toString()
    } catch (error: Exception) {
      android.util.Log.w("WGSBridge", "Command $command failed", error)
      JSONObject()
          .put("ok", false)
          .put("error", error.message ?: error.toString())
          .toString()
    }
  }
}
