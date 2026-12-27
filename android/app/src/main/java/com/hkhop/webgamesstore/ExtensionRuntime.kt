package com.hkhop.webgamesstore

import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.io.File
import java.net.URI
import java.security.MessageDigest
import java.util.zip.ZipInputStream

/**
 * Runs a game's catalog Chrome extensions (MV3 archives under
 * `games/<folder>/extensions/<id>/`) inside the Android WebView.
 *
 * Android has no extension API in any browser engine it ships, so this is a
 * small MV3 content-script runtime: extensions are downloaded and verified at
 * install/repair time exactly like on desktop, then each page load injects
 * the matching content scripts, honours declarativeNetRequest
 * modifyHeaders rules (by wrapping fetch/XMLHttpRequest before the page's own
 * scripts run), and serves `chrome.runtime.getURL()` resources through a
 * `wgs-ext://` scheme. It covers the content-script surface real catalog
 * extensions use; background pages/service workers are not run.
 */
object ExtensionRuntime {
  private const val MAX_ARCHIVE_BYTES = 32L * 1024 * 1024

  data class ContentScript(
      val matches: List<String>,
      val js: List<String>,
      val css: List<String>,
      val runAt: String,
  )

  class Loaded(
      val id: String,
      val dir: File,
      val scripts: List<ContentScript>,
      val dnrJson: String?, // rules JSON text, or null
  )

  fun dirFor(gameDir: File, extId: String): File = File(gameDir, "extensions/$extId")

  private fun markerFile(gameDir: File, extId: String): File =
      File(gameDir, "extensions/$extId.json")

  private fun markerMatches(gameDir: File, ext: JSONObject): Boolean {
    val file = markerFile(gameDir, ext.optString("id"))
    if (!File(dirFor(gameDir, ext.optString("id")), "manifest.json").isFile || !file.isFile) {
      return false
    }
    val marker = try {
      JSONObject(file.readText())
    } catch (error: Exception) {
      return false
    }
    return marker.optString("url") == ext.optString("url").trim() &&
        marker.optString("sha256").equals(ext.optString("sha256").trim(), ignoreCase = true) &&
        marker.optString("version") == ext.optString("version").trim()
  }

  fun updateAvailable(gameDir: File, ext: JSONObject): Boolean = !markerMatches(gameDir, ext)

  /**
   * Download (or reuse) one catalog extension into the game's folder,
   * verifying the pinned SHA-256 when the catalog provides one.
   * [fetch] streams bytes and reports (downloaded, total?).
   */
  fun ensureDownloaded(
      gameDir: File,
      ext: JSONObject,
      fetch: (url: String, onBytes: (Long, Long?) -> Unit) -> ByteArray,
      onProgress: (stage: String, downloaded: Long, total: Long?, message: String) -> Unit,
  ): File {
    val id = ext.optString("id")
    val dir = dirFor(gameDir, id)
    if (markerMatches(gameDir, ext)) return dir

    val title = ext.optString("name").ifEmpty { id }
    onProgress("downloading", 0, null, "Downloading $title")
    var lastEmit = 0L
    val bytes =
        fetch(ext.optString("url").trim()) { downloaded, total ->
          if (System.currentTimeMillis() - lastEmit >= 120) {
            lastEmit = System.currentTimeMillis()
            onProgress("downloading", downloaded, total, "Downloading $title")
          }
        }
    if (bytes.size > MAX_ARCHIVE_BYTES) {
      throw IllegalStateException("$title download is unexpectedly large.")
    }
    val expected = ext.optString("sha256").trim().lowercase()
    if (expected.isNotEmpty()) {
      val actual =
          MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
      if (actual != expected) {
        throw IllegalStateException(
            "$title download did not match its pinned checksum and was discarded.")
      }
    }
    onProgress("extracting", 0, null, "Extracting $title…")
    extractArchive(bytes, dir)
    val marker =
        JSONObject()
            .put("url", ext.optString("url").trim())
            .put("sha256", expected)
            .put("version", ext.optString("version").trim())
    markerFile(gameDir, id).apply {
      parentFile?.mkdirs()
      writeText(marker.toString())
    }
    onProgress("done", 0, null, "$title ready")
    return dir
  }

  /** Drop downloaded extensions the catalog no longer lists for this game. */
  fun pruneRemoved(gameDir: File, declared: JSONArray?) {
    val root = File(gameDir, "extensions")
    if (!root.isDirectory) return
    val keep = HashSet<String>()
    if (declared != null) {
      for (i in 0 until declared.length()) {
        declared.optJSONObject(i)?.optString("id")?.let { keep.add(it) }
      }
    }
    root.listFiles()?.forEach { entry ->
      val id = entry.name.removeSuffix(".json")
      if (id !in keep && !entry.name.startsWith(".")) {
        entry.deleteRecursively()
      }
    }
  }

  private fun crxZipOffset(bytes: ByteArray): Int {
    if (bytes.size >= 4 && bytes[0] == 'P'.code.toByte() && bytes[1] == 'K'.code.toByte()) {
      return 0
    }
    if (bytes.size < 12 || String(bytes, 0, 4) != "Cr24") {
      throw IllegalStateException("The downloaded file is not a valid extension archive.")
    }
    fun u32(at: Int): Long =
        (bytes[at].toLong() and 0xff) or
            ((bytes[at + 1].toLong() and 0xff) shl 8) or
            ((bytes[at + 2].toLong() and 0xff) shl 16) or
            ((bytes[at + 3].toLong() and 0xff) shl 24)
    val offset =
        when (u32(4)) {
          3L -> 12 + u32(8)
          2L -> {
            if (bytes.size < 16) throw IllegalStateException("Invalid extension header.")
            16 + u32(8) + u32(12)
          }
          else -> throw IllegalStateException("Invalid extension header.")
        }
    if (offset < 0 || offset >= bytes.size) {
      throw IllegalStateException("Invalid extension header.")
    }
    return offset.toInt()
  }

  private fun extractArchive(bytes: ByteArray, destination: File) {
    if (destination.exists()) destination.deleteRecursively()
    destination.mkdirs()
    val offset = crxZipOffset(bytes)
    val destPath = destination.canonicalPath
    ZipInputStream(ByteArrayInputStream(bytes, offset, bytes.size - offset)).use { zip ->
      var entry = zip.nextEntry
      while (entry != null) {
        val name = entry.name
        if (!name.startsWith("_metadata/")) {
          val out = File(destination, name)
          if (out.canonicalPath.startsWith(destPath + File.separator) ||
              out.canonicalPath == destPath) {
            if (entry.isDirectory) {
              out.mkdirs()
            } else {
              out.parentFile?.mkdirs()
              out.outputStream().use { zip.copyTo(it) }
            }
          }
        }
        entry = zip.nextEntry
      }
    }
    // Archives sometimes wrap everything in one top-level folder; lift it.
    if (!File(destination, "manifest.json").isFile) {
      destination.listFiles()?.firstOrNull {
        it.isDirectory && File(it, "manifest.json").isFile
      }?.let { wrapped ->
        wrapped.listFiles()?.forEach { child ->
          child.renameTo(File(destination, child.name))
        }
        wrapped.delete()
      }
    }
    if (!File(destination, "manifest.json").isFile) {
      throw IllegalStateException("The downloaded extension did not contain a manifest.json.")
    }
  }

  /* ------------------------------ loading ------------------------------ */

  fun load(gameDir: File, extensions: JSONArray?): List<Loaded> {
    if (extensions == null) return emptyList()
    val result = ArrayList<Loaded>()
    for (i in 0 until extensions.length()) {
      val ext = extensions.optJSONObject(i) ?: continue
      val id = ext.optString("id")
      val dir = dirFor(gameDir, id)
      val manifestFile = File(dir, "manifest.json")
      if (!manifestFile.isFile) continue
      val manifest =
          try {
            JSONObject(manifestFile.readText())
          } catch (error: Exception) {
            continue
          }
      val scripts = ArrayList<ContentScript>()
      val blocks = manifest.optJSONArray("content_scripts") ?: JSONArray()
      for (j in 0 until blocks.length()) {
        val block = blocks.optJSONObject(j) ?: continue
        val matchList = block.optJSONArray("matches") ?: JSONArray()
        val matches = (0 until matchList.length()).map { matchList.optString(it) }
        fun files(key: String): List<String> {
          val arr = block.optJSONArray(key) ?: return emptyList()
          return (0 until arr.length()).map { arr.optString(it) }.filter { it.isNotEmpty() }
        }
        scripts.add(
            ContentScript(
                matches = matches,
                js = files("js"),
                css = files("css"),
                runAt = block.optString("run_at", "document_idle"),
            ))
      }
      var dnrJson: String? = null
      val dnr = manifest.optJSONObject("declarative_net_request")
      val ruleSets = dnr?.optJSONArray("rule_resources")
      if (ruleSets != null && ruleSets.length() > 0) {
        val first = ruleSets.optJSONObject(0)
        val path = first?.optString("path")
        if (!path.isNullOrEmpty()) {
          val rulesFile = File(dir, path)
          if (rulesFile.isFile) dnrJson = rulesFile.readText()
        }
      }
      result.add(Loaded(id, dir, scripts, dnrJson))
    }
    return result
  }

  /** Chrome match-pattern subset: `<scheme>://<host>/<path>` with `*` wildcards. */
  fun urlMatches(pattern: String, url: String): Boolean {
    val sep = pattern.indexOf("://")
    if (sep < 0) return false
    val scheme = pattern.substring(0, sep)
    val rest = pattern.substring(sep + 3)
    val slash = rest.indexOf('/')
    val hostPattern = if (slash < 0) rest else rest.substring(0, slash)
    val pathPattern = if (slash < 0) "/*" else rest.substring(slash)
    val uri =
        try {
          URI(url)
        } catch (error: Exception) {
          return false
        }
    val urlScheme = uri.scheme?.lowercase() ?: return false
    if (scheme == "*") {
      if (urlScheme != "http" && urlScheme != "https") return false
    } else if (!scheme.equals(urlScheme, ignoreCase = true)) {
      return false
    }
    val host = (uri.host ?: return false).lowercase()
    val hostOk =
        when {
          hostPattern == "*" -> true
          hostPattern.startsWith("*.") -> {
            val suffix = hostPattern.substring(2).lowercase()
            host == suffix || host.endsWith(".$suffix")
          }
          else -> host.equals(hostPattern, ignoreCase = true)
        }
    if (!hostOk) return false
    val path = (uri.rawPath ?: "/") + (uri.rawQuery?.let { "?$it" } ?: "")
    val regex = Regex("^" + pathPattern.map { if (it == '*') ".*" else Regex.escape(it.toString()) }.joinToString("") + "$")
    return regex.matches(path)
  }

  fun matchesAny(loaded: Loaded, url: String): Boolean =
      loaded.scripts.any { script -> script.matches.any { urlMatches(it, url) } }

  /* ------------------------------ injection ------------------------------ */

  /**
   * JS run before the page's matching content scripts: a minimal
   * `chrome.runtime`/`chrome.storage` shim plus fetch/XHR header injection
   * for the extension's declarativeNetRequest modifyHeaders rules.
   */
  fun shimScript(loaded: Loaded): String {
    val idJson = JSONObject.quote(loaded.id)
    val rulesJson =
        if (loaded.dnrJson == null) {
          "[]"
        } else {
          try {
            val parsed = JSONArray(loaded.dnrJson)
            val slim = JSONArray()
            for (i in 0 until parsed.length()) {
              val rule = parsed.optJSONObject(i) ?: continue
              val action = rule.optJSONObject("action") ?: continue
              if (action.optString("type") != "modifyHeaders") continue
              val headers = action.optJSONArray("requestHeaders") ?: continue
              val condition = rule.optJSONObject("condition")
              val urlFilter = condition?.optString("urlFilter") ?: continue
              // Chrome urlFilter "||host/path" / "|https://host/" anchors are
              // treated as a plain substring match against the full URL.
              val needle = urlFilter.trim('|')
              for (h in 0 until headers.length()) {
                val header = headers.optJSONObject(h) ?: continue
                if (header.optString("operation") == "set") {
                  slim.put(
                      JSONObject()
                          .put("header", header.optString("header"))
                          .put("value", header.optString("value"))
                          .put("substr", needle))
                }
              }
            }
            slim.toString()
          } catch (error: Exception) {
            "[]"
          }
        }
    return """
      (function(){
        try {
          if (window.chrome && window.chrome.runtime && window.chrome.runtime.id === $idJson) return;
          window.chrome = window.chrome || {};
          var chrome = window.chrome;
          chrome.runtime = chrome.runtime || {};
          chrome.runtime.id = $idJson;
          chrome.runtime.getURL = function(p) {
            return "wgs-ext://" + $idJson + "/" + String(p).replace(/^\/+/, "");
          };
          if (!chrome.storage) {
            chrome.storage = {};
            var makeArea = function() {
              var KEY = "wgs-ext-storage:" + $idJson;
              function load() { try { return JSON.parse(localStorage.getItem(KEY) || "{}"); } catch (e) { return {}; } }
              function save(o) { try { localStorage.setItem(KEY, JSON.stringify(o)); } catch (e) {} }
              return {
                get: function(k, cb) {
                  var o = load(), r = {};
                  if (k == null) { r = o; }
                  else if (typeof k === "string") { if (k in o) r[k] = o[k]; }
                  else if (Array.isArray(k)) { k.forEach(function(x) { if (x in o) r[x] = o[x]; }); }
                  else { Object.keys(k).forEach(function(x) { r[x] = x in o ? o[x] : k[x]; }); }
                  if (cb) cb(r);
                  return Promise.resolve(r);
                },
                set: function(o, cb) { var s = load(); Object.assign(s, o); save(s); if (cb) cb(); return Promise.resolve(); },
                remove: function(k, cb) { var s = load(); (Array.isArray(k) ? k : [k]).forEach(function(x) { delete s[x]; }); save(s); if (cb) cb(); return Promise.resolve(); },
                clear: function(cb) { save({}); if (cb) cb(); return Promise.resolve(); }
              };
            };
            chrome.storage.local = makeArea();
            chrome.storage.sync = chrome.storage.local;
          }
          var RULES = $rulesJson;
          if (RULES.length) {
            function hdrs(u) {
              var h = {};
              RULES.forEach(function(r) { if (String(u).indexOf(r.substr) >= 0) h[r.header] = r.value; });
              return h;
            }
            if (window.fetch) {
              var nativeFetch = window.fetch;
              window.fetch = function(input, init) {
                try {
                  var u = (typeof input === "string") ? input : (input && input.url) || "";
                  var h = hdrs(u);
                  var keys = Object.keys(h);
                  if (keys.length) {
                    init = init || {};
                    var reqH = new Headers(init.headers || (input && input.headers) || undefined);
                    keys.forEach(function(k) { reqH.set(k, h[k]); });
                    init.headers = reqH;
                    if (typeof input !== "string" && input && input.clone) {
                      input = new Request(input, init);
                    }
                  }
                } catch (e) {}
                return nativeFetch.call(this, input, init);
              };
            }
            if (window.XMLHttpRequest) {
              var xo = XMLHttpRequest.prototype.open;
              var xs = XMLHttpRequest.prototype.send;
              XMLHttpRequest.prototype.open = function(m, u) {
                this.__wgsUrl = String(u);
                return xo.apply(this, arguments);
              };
              XMLHttpRequest.prototype.send = function(body) {
                try {
                  var h = hdrs(this.__wgsUrl || "");
                  var self = this;
                  Object.keys(h).forEach(function(k) { try { self.setRequestHeader(k, h[k]); } catch (e) {} });
                } catch (e) {}
                return xs.apply(this, arguments);
              };
            }
          }
        } catch (e) { console.error(e); }
      })();
    """.trimIndent()
  }

  fun mimeFor(name: String): String =
      when (name.substringAfterLast('.').lowercase()) {
        "svg" -> "image/svg+xml"
        "png" -> "image/png"
        "jpg", "jpeg" -> "image/jpeg"
        "gif" -> "image/gif"
        "webp" -> "image/webp"
        "ico" -> "image/x-icon"
        "js" -> "application/javascript"
        "css" -> "text/css"
        "json" -> "application/json"
        "html", "htm" -> "text/html"
        "txt" -> "text/plain"
        else -> "application/octet-stream"
      }
}
