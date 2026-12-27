package com.hkhop.webgamesstore

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.webkit.WebView
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.nio.charset.StandardCharsets
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The mobile backend of the store: catalog fetch/cache from the catalog URLs,
 * installed games as `games/<folder>/game.json` under the app's files folder.
 *
 * Android games run as their own app task ([GameActivity], plus a pinned
 * home-screen shortcut on install) in the system WebView — Android's
 * Chromium engine, which every app shares and which cannot be bundled or
 * replaced by an APK. The engine version is therefore reported as the
 * "bundled" runtime and only ever changes with the device's WebView update
 * (and with store updates that raise the minimum WebView version). Catalog
 * extensions are downloaded into the game's folder at install/repair and
 * run by [ExtensionRuntime] when the game launches.
 */
class StoreBackend(private val context: Context) {
  val dataDir: File = context.filesDir
  val gamesDir = File(dataDir, "games")
  private val cacheFile = File(dataDir, "catalog-cache.json")
  private val linkCacheFile = File(dataDir, "link-preview-cache.json")
  private val cacheLock = Any()
  private val enriching = AtomicBoolean(false)
  private val sourcesFile = File(dataDir, "catalog-sources.json")
  private val defaultCatalog =
      "https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog.json"

  /** Store-progress events pushed to the store WebView (set by MainActivity). */
  var progressSink: ((JSONObject) -> Unit)? = null

  /** Fired when background link-metadata enrichment lands in the cache. */
  var catalogEnrichedSink: (() -> Unit)? = null

  fun handle(command: String, args: JSONObject): Any? {
    return when (command) {
      "get_platform" -> "android"
      "get_app_version" -> appVersion()
      "get_app_settings", "set_dedicated_graphics", "set_play_without_asset_download" -> appSettings()
      "get_catalog_sources" -> JSONArray(catalogSources())
      "save_catalog_sources" -> saveCatalogSources(args)
      "load_cached_catalog" -> loadCachedCatalog()
      "load_catalog" -> loadCatalog()
      "list_installed" -> installedArray()
      "install_game" -> installGame(args.optString("gameId"))
      "uninstall_game" -> {
        uninstallGame(args.optString("gameId"))
        JSONObject.NULL
      }
      "launch_game" -> launchGame(args.optString("gameId"))
      "open_game_view" -> {
        // launch_game already opened the game as its own task; this is only
        // a fallback for a bare URL with no installed game behind it.
        if (RunningGames.ids().isEmpty()) GameView.open(args.optString("url"))
        JSONObject.NULL
      }
      "close_game_view" -> {
        GameView.close()
        JSONObject.NULL
      }
      "running_games" -> JSONArray(RunningGames.ids())
      "close_game" -> {
        RunningGames.close(args.optString("gameId"))
        JSONObject.NULL
      }
      "refresh_game_metadata" -> refreshGameMetadata(args.optString("gameId"))
      "get_runtime_status" -> runtimeStatus()
      "update_runtimes" -> updateRuntimes()
      "check_for_update" -> checkForUpdate()
      "install_update" -> {
        installUpdate()
        JSONObject.NULL
      }
      "clear_caches" -> clearCaches()
      else -> throw IllegalArgumentException("Unknown command: $command")
    }
  }

  /* ------------------------------ basics ------------------------------ */

  private fun appVersion(): String =
      try {
        context.packageManager.getPackageInfo(context.packageName, 0).versionName ?: "0"
      } catch (error: Exception) {
        "0"
      }

  private fun appSettings(): JSONObject =
      JSONObject()
          .put("dedicated_graphics", false)
          .put("hybrid_graphics", false)
          .put("play_without_asset_download", false)

  /** Version of the Chromium engine every WebView here runs on. */
  fun bundledChromiumVersion(): String =
      try {
        WebView.getCurrentWebViewPackage()?.versionName ?: "unknown"
      } catch (error: Exception) {
        "unknown"
      }

  private fun emitProgress(
      kind: String,
      gameId: String?,
      version: String?,
      stage: String,
      downloaded: Long,
      total: Long?,
      message: String,
  ) {
    val event =
        JSONObject()
            .put("kind", kind)
            .put("game_id", gameId ?: JSONObject.NULL)
            .put("version", version ?: JSONObject.NULL)
            .put("stage", stage)
            .put("downloaded", downloaded)
            .put("total", total ?: JSONObject.NULL)
            .put("message", message)
    progressSink?.invoke(event)
  }

  /* ------------------------------ catalog ------------------------------ */

  private fun validSource(url: String): Boolean =
      url.startsWith("https://") || url.startsWith("http://")

  private fun catalogSources(): List<String> {
    val raw = if (sourcesFile.isFile) sourcesFile.readText() else return listOf(defaultCatalog)
    val list =
        try {
          val arr = JSONArray(raw)
          (0 until arr.length()).map { arr.getString(it).trim() }.filter { validSource(it) }
        } catch (error: Exception) {
          emptyList()
        }
    return if (list.isEmpty()) listOf(defaultCatalog) else list
  }

  private fun saveCatalogSources(args: JSONObject): JSONArray {
    val arr = args.optJSONArray("sources") ?: JSONArray()
    val list =
        (0 until arr.length())
            .map { arr.getString(it).trim() }
            .filter { validSource(it) }
            .distinct()
    val result = if (list.isEmpty()) listOf(defaultCatalog) else list
    sourcesFile.writeText(JSONArray(result).toString())
    return JSONArray(result)
  }

  private fun readCache(): JSONObject? =
      try {
        if (cacheFile.isFile) JSONObject(cacheFile.readText()) else null
      } catch (error: Exception) {
        null
      }

  private fun loadCachedCatalog(): Any? {
    val cached = readCache() ?: return null
    val games = cached.optJSONArray("games") ?: JSONArray()
    applyCachedMeta(games)
    return JSONObject()
        .put("games", games)
        .put("sources", JSONArray(catalogSources()))
        .put("offline", false)
        .put("fetched_at", cached.optLong("fetched_at", 0))
  }

  private fun loadCatalog(): JSONObject {
    val sources = catalogSources()
    val cached = readCache()
    val merged = LinkedHashMap<String, JSONObject>()
    var failure: Exception? = null

    for (source in sources) {
      try {
        val games = JSONObject(httpGet(source)).optJSONArray("games") ?: JSONArray()
        for (i in 0 until games.length()) {
          val game = games.optJSONObject(i) ?: continue
          val id = game.optString("id").trim()
          if (id.isEmpty()) continue
          if (!merged.containsKey(id)) merged[id] = game
        }
      } catch (error: Exception) {
        failure = error
      }
    }

    if (merged.isEmpty() && failure != null) {
      if (cached != null) {
        return JSONObject()
            .put("games", cached.optJSONArray("games") ?: JSONArray())
            .put("sources", JSONArray(sources))
            .put("offline", true)
            .put("fetched_at", cached.optLong("fetched_at", 0))
      }
      throw IllegalStateException("Could not load the catalog: ${failure.message}")
    }

    val games = JSONArray()
    merged.values.forEach { games.put(it) }
    // Cached link metadata only (disk, no network); fresh page fetches
    // happen in the background pass spawned below.
    applyCachedMeta(games)
    val fetchedAt = System.currentTimeMillis() / 1000
    synchronized(cacheLock) {
      cacheFile.writeText(
          JSONObject().put("fetched_at", fetchedAt).put("games", games).toString())
    }
    syncInstalled(games)
    spawnEnrichment(snapshotGames(games))
    return JSONObject()
        .put("games", games)
        .put("sources", JSONArray(sources))
        .put("offline", false)
        .put("fetched_at", fetchedAt)
  }

  private fun openConnection(url: String): HttpURLConnection {
    val connection = URL(url).openConnection() as HttpURLConnection
    connection.connectTimeout = 15000
    connection.readTimeout = 60000
    connection.setRequestProperty("User-Agent", "WebGames Store Android")
    connection.instanceFollowRedirects = true
    return connection
  }

  private fun httpGet(url: String): String {
    val connection = openConnection(url)
    try {
      val code = connection.responseCode
      if (code !in 200..299) throw IllegalStateException("HTTP $code for $url")
      return connection.inputStream.bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
    } finally {
      connection.disconnect()
    }
  }

  private fun httpGetBytes(
      url: String,
      onBytes: (downloaded: Long, total: Long?) -> Unit = { _, _ -> },
  ): ByteArray {
    val connection = openConnection(url)
    try {
      val code = connection.responseCode
      if (code !in 200..299) throw IllegalStateException("HTTP $code for $url")
      val total = connection.contentLengthLong.takeIf { it > 0 }
      val out = java.io.ByteArrayOutputStream()
      val buffer = ByteArray(64 * 1024)
      var downloaded = 0L
      connection.inputStream.use { input ->
        while (true) {
          val read = input.read(buffer)
          if (read < 0) break
          out.write(buffer, 0, read)
          downloaded += read
          onBytes(downloaded, total)
        }
      }
      return out.toByteArray()
    } finally {
      connection.disconnect()
    }
  }

  /* ------------------------------ link metadata ------------------------------ */

  private fun snapshotGames(games: JSONArray): List<JSONObject> =
      (0 until games.length()).mapNotNull { games.optJSONObject(it) }
          .map { JSONObject(it.toString()) }

  private fun applyLinkMeta(game: JSONObject, meta: LinkMeta.Meta) {
    if (game.optString("preview").isBlank() && meta.image.isNotBlank()) {
      game.put("preview", meta.image.trim())
    }
    val catalogIcon = game.optString("icon").trim()
    val chosen =
        when {
          catalogIcon.isNotEmpty() -> catalogIcon
          meta.pwaIcon.isNotBlank() -> meta.pwaIcon.trim()
          else -> meta.favicon.trim()
        }
    if (chosen.isNotEmpty()) game.put("app_icon", chosen)
    if (meta.description.isNotBlank()) game.put("description", meta.description.trim())
  }

  private fun applyCachedMeta(games: JSONArray, cache: Map<String, LinkMeta.Cached>? = null) {
    val entries = cache ?: LinkMeta.loadCache(linkCacheFile)
    if (entries.isEmpty()) return
    for (i in 0 until games.length()) {
      val game = games.optJSONObject(i) ?: continue
      entries[game.optString("url")]?.let { applyLinkMeta(game, it.toMeta()) }
    }
  }

  /** Fetch one page (capped) and return text + final URL, or null on any
   *  failure / non-HTML response — like desktop's linkmeta::fetch. */
  private fun fetchPage(url: String, maxBytes: Int, requireHtml: Boolean): Pair<String, String>? {
    val connection = openConnection(url)
    connection.readTimeout = 8000
    connection.setRequestProperty("User-Agent", LinkMeta.BROWSER_USER_AGENT)
    connection.setRequestProperty(
        "Accept",
        if (requireHtml) {
          "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8"
        } else {
          "application/manifest+json,application/json,*/*;q=0.8"
        })
    connection.setRequestProperty("Accept-Language", "en-US,en;q=0.9")
    try {
      if (connection.responseCode !in 200..299) return null
      if (requireHtml) {
        val contentType = connection.contentType?.lowercase().orEmpty()
        if (contentType.isNotEmpty() && !contentType.contains("html") && !contentType.contains("xml")) {
          return null
        }
      }
      val out = java.io.ByteArrayOutputStream()
      val buffer = ByteArray(64 * 1024)
      connection.inputStream.use { input ->
        while (out.size() < maxBytes) {
          val read = input.read(buffer, 0, minOf(buffer.size, maxBytes - out.size()))
          if (read < 0) break
          out.write(buffer, 0, read)
        }
      }
      if (out.size() == 0) return null
      val text = String(out.toByteArray(), StandardCharsets.UTF_8)
      val finalUrl = connection.url?.toString() ?: url
      return text to finalUrl
    } catch (error: Exception) {
      return null
    } finally {
      connection.disconnect()
    }
  }

  private fun fetchLinkMeta(url: String): LinkMeta.Meta? {
    val (html, finalUrl) = fetchPage(url, LinkMeta.MAX_HTML_BYTES, requireHtml = true) ?: return null
    var meta = LinkMeta.parseMetadata(html, finalUrl)
    if (meta.manifest.isNotEmpty()) {
      fetchPage(meta.manifest, 1024 * 1024, requireHtml = false)?.let { (text, manifestUrl) ->
        meta = meta.copy(pwaIcon = LinkMeta.parseManifestIcon(text, manifestUrl))
      }
    }
    return meta
  }

  private fun mergeCachedLink(
      previous: LinkMeta.Cached?,
      meta: LinkMeta.Meta,
      now: Long,
  ): LinkMeta.Cached {
    fun keep(new: String, old: String?): String = if (new.isBlank()) old ?: "" else new
    return LinkMeta.Cached(
        fetchedAt = now,
        title = keep(meta.title, previous?.title),
        description = keep(meta.description, previous?.description),
        image = keep(meta.image, previous?.image),
        favicon = keep(meta.favicon, previous?.favicon),
        pwaIcon = keep(meta.pwaIcon, previous?.pwaIcon),
        manifestChecked = true,
    )
  }

  private fun spawnEnrichment(games: List<JSONObject>) {
    if (games.isEmpty()) return
    if (!enriching.compareAndSet(false, true)) return
    Thread {
      try {
        enrichBackground(games)
      } finally {
        enriching.set(false)
      }
    }.start()
  }

  private fun enrichBackground(games: List<JSONObject>) {
    val now = System.currentTimeMillis() / 1000
    val cache = LinkMeta.loadCache(linkCacheFile)
    val pending = ArrayList<String>()
    for (game in games) {
      val url = game.optString("url")
      if (url.isEmpty()) continue
      val entry = cache[url]
      if (entry == null || !LinkMeta.isFresh(entry, now)) pending.add(url)
    }
    if (pending.isNotEmpty()) {
      val executor = Executors.newFixedThreadPool(4)
      try {
        val futures =
            pending.map { url -> url to executor.submit<LinkMeta.Meta?> { fetchLinkMeta(url) } }
        for ((url, future) in futures) {
          val meta =
              try {
                future.get()
              } catch (error: Exception) {
                null
              }
          if (meta == null) continue
          if (meta.isEmpty() && !cache.containsKey(url)) continue
          cache[url] = mergeCachedLink(cache[url], meta, now)
        }
      } finally {
        executor.shutdown()
      }
      LinkMeta.saveCache(linkCacheFile, cache)
    }
    // Persist onto whatever catalog is cached now (a newer load may have
    // landed meanwhile), then tell the frontend to re-read it.
    synchronized(cacheLock) {
      val cached = readCache() ?: return
      val current = cached.optJSONArray("games") ?: JSONArray()
      applyCachedMeta(current, cache)
      cacheFile.writeText(
          JSONObject()
              .put("fetched_at", cached.optLong("fetched_at", 0))
              .put("games", current)
              .toString())
      syncInstalled(current)
    }
    catalogEnrichedSink?.invoke()
  }

  private fun refreshGameMetadata(id: String): JSONObject {
    val entry =
        catalogEntry(id)
            ?: throw IllegalArgumentException(
                "Game '$id' was not found in the catalog. Refresh the catalog and try again.")
    val enriched = JSONObject(entry.toString())
    val now = System.currentTimeMillis() / 1000
    val cache = LinkMeta.loadCache(linkCacheFile)
    val url = enriched.optString("url")
    val existing = cache[url]
    if (existing == null || !LinkMeta.isFresh(existing, now)) {
      val meta = fetchLinkMeta(url)
      if (meta != null && !(meta.isEmpty() && existing == null)) {
        cache[url] = mergeCachedLink(existing, meta, now)
        LinkMeta.saveCache(linkCacheFile, cache)
      }
    }
    cache[url]?.let { applyLinkMeta(enriched, it.toMeta()) }
    synchronized(cacheLock) {
      val cached = readCache()
      if (cached != null) {
        val games = cached.optJSONArray("games") ?: JSONArray()
        for (i in 0 until games.length()) {
          if (games.optJSONObject(i)?.optString("id") == id) {
            games.put(i, enriched)
            break
          }
        }
        cacheFile.writeText(
            JSONObject()
                .put("fetched_at", cached.optLong("fetched_at", 0))
                .put("games", games)
                .toString())
      }
    }
    syncInstalled(JSONArray().put(enriched))
    return enriched
  }

  /* ------------------------------ installed games ------------------------------ */

  private fun listInstalled(): List<JSONObject> {
    if (!gamesDir.isDirectory) return emptyList()
    val result = ArrayList<JSONObject>()
    gamesDir.listFiles()?.forEach { folder ->
      val meta = File(folder, "game.json")
      if (meta.isFile) {
        try {
          result.add(JSONObject(meta.readText()))
        } catch (_: Exception) {}
      }
    }
    return result
  }

  private fun installedArray(): JSONArray {
    val array = JSONArray()
    listInstalled().forEach { array.put(it) }
    return array
  }

  fun findInstalled(id: String): JSONObject? =
      listInstalled().firstOrNull { it.optString("id") == id }

  fun isInstalled(id: String): Boolean = findInstalled(id) != null

  private fun gameDirOf(record: JSONObject): File =
      File(gamesDir, record.optString("folder"))

  private fun catalogEntry(id: String): JSONObject? {
    val games = readCache()?.optJSONArray("games") ?: return null
    for (i in 0 until games.length()) {
      val game = games.optJSONObject(i) ?: continue
      if (game.optString("id") == id) return game
    }
    return null
  }

  private fun sanitizeFolderName(name: String): String {
    val cleaned =
        name.replace(Regex("[\\\\/:*?\"<>|\\u0000-\\u001f]"), "_").trim().trimEnd('.')
    return if (cleaned.isEmpty()) "game" else cleaned.take(64)
  }

  private fun uniqueFolderFor(entry: JSONObject, id: String): String {
    val base = sanitizeFolderName(entry.optString("name", id))
    var candidate = base
    var index = 2
    while (true) {
      val dir = File(gamesDir, candidate)
      if (!dir.exists()) return candidate
      val existing = findInstalled(id)
      if (existing != null && existing.optString("folder") == candidate) return candidate
      candidate = "$base-$index"
      index += 1
    }
  }

  private fun installGame(id: String): JSONObject {
    return DownloadTracker.track(context) { installGameInternal(id) }
  }

  private fun installGameInternal(id: String): JSONObject {
    val entry =
        catalogEntry(id)
            ?: throw IllegalArgumentException(
                "Game '$id' was not found in the catalog. Refresh the catalog and try again.")

    gamesDir.mkdirs()
    val existing = findInstalled(id)
    val folder = existing?.optString("folder")?.takeIf { it.isNotEmpty() } ?: uniqueFolderFor(entry, id)
    val dir = File(gamesDir, folder)
    dir.mkdirs()

    // Per-game extensions download with the game (checksum-verified), like
    // on desktop; they are never downloaded at launch.
    val extensions = entry.optJSONArray("extensions")
    if (extensions != null) {
      for (i in 0 until extensions.length()) {
        val ext = extensions.optJSONObject(i) ?: continue
        ExtensionRuntime.ensureDownloaded(
            dir,
            ext,
            fetch = { url, onBytes -> httpGetBytes(url, onBytes) },
            onProgress = { stage, downloaded, total, message ->
              emitProgress("extension", id, ext.optString("id"), stage, downloaded, total, message)
            },
        )
      }
    }
    ExtensionRuntime.pruneRemoved(dir, extensions)
    downloadIcon(dir, entry)

    val now = System.currentTimeMillis() / 1000
    val record = JSONObject(entry.toString())
    record.put("folder", folder)
    record.put("runtime_version", bundledChromiumVersion())
    record.put("installed_at", existing?.optLong("installed_at", now) ?: now)
    existing?.optLong("last_launched_at")?.let { record.put("last_launched_at", it) }
    File(dir, "game.json").writeText(record.toString())

    // Android installs games as apps: pin a home-screen shortcut that
    // opens the game directly in its own task.
    (context as? Activity)?.let { activity ->
      try {
        LauncherShortcuts.pin(activity, record, dir)
      } catch (_: Exception) {}
    }
    return record
  }

  /** Best-effort square icon for the game's launcher shortcut. */
  private fun downloadIcon(dir: File, entry: JSONObject) {
    val candidates =
        listOf(entry.optString("icon"), entry.optString("preview")).filter { it.isNotEmpty() }
    for (candidate in candidates) {
      try {
        val bytes = httpGetBytes(candidate)
        if (bytes.size > 5 * 1024 * 1024) continue
        val bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size) ?: continue
        val side = minOf(bitmap.width, bitmap.height)
        val x = (bitmap.width - side) / 2
        val y = (bitmap.height - side) / 2
        val square = Bitmap.createBitmap(bitmap, x, y, side, side)
        val scaled = Bitmap.createScaledBitmap(square, 512, 512, true)
        File(dir, "icon.png").outputStream().use { out ->
          scaled.compress(Bitmap.CompressFormat.PNG, 100, out)
        }
        return
      } catch (_: Exception) {}
    }
  }

  private fun uninstallGame(id: String) {
    val installed = findInstalled(id)
        ?: throw IllegalArgumentException("Game '$id' is not installed.")
    LauncherShortcuts.remove(context, id)
    val folder = installed.optString("folder")
    if (folder.isNotEmpty()) File(gamesDir, folder).deleteRecursively()
  }

  private fun launchGame(id: String): String {
    val installed = findInstalled(id)
        ?: throw IllegalArgumentException("Game '$id' is not installed.")
    val url = installed.optString("url")
    if (url.isEmpty()) throw IllegalStateException("${installed.optString("name")} has no URL.")

    val now = System.currentTimeMillis() / 1000
    installed.put("last_launched_at", now)
    val folder = installed.optString("folder")
    if (folder.isNotEmpty()) {
      File(gamesDir, folder).resolve("game.json").writeText(installed.toString())
    }
    // The game launches as its own app task, not as an overlay in the store.
    val intent =
        GameActivity.intent(context, installed)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    context.startActivity(intent)
    return url
  }

  private fun syncInstalled(games: JSONArray) {
    val byId = HashMap<String, JSONObject>()
    for (i in 0 until games.length()) {
      val game = games.optJSONObject(i) ?: continue
      byId[game.optString("id")] = game
    }
    listInstalled().forEach { installed ->
      val entry = byId[installed.optString("id")] ?: return@forEach
      val folder = installed.optString("folder")
      val merged = JSONObject(entry.toString())
      merged.put("folder", folder)
      merged.put(
          "runtime_version",
          installed.optString("runtime_version").ifEmpty { bundledChromiumVersion() })
      merged.put("installed_at", installed.optLong("installed_at", 0))
      merged.put("last_launched_at", installed.optLong("last_launched_at", 0))
      if (folder.isNotEmpty()) {
        File(gamesDir, folder).resolve("game.json").writeText(merged.toString())
      }
    }
  }

  /* ------------------------------ runtime / extensions ------------------------------ */

  private fun extensionUpdates(): JSONArray {
    val updates = JSONArray()
    for (installed in listInstalled()) {
      val exts = installed.optJSONArray("extensions") ?: continue
      val dir = gameDirOf(installed)
      for (i in 0 until exts.length()) {
        val ext = exts.optJSONObject(i) ?: continue
        if (ExtensionRuntime.updateAvailable(dir, ext)) {
          updates.put(
              JSONObject()
                  .put("title", ext.optString("name").ifEmpty { ext.optString("id") })
                  .put("game_id", installed.optString("id"))
                  .put("id", ext.optString("id"))
                  .put("latest_version", ext.optString("version"))
                  .put("current_version", JSONObject.NULL))
        }
      }
    }
    return updates
  }

  private fun runtimeStatus(error: String? = null, offline: Boolean = false): JSONObject {
    val version = bundledChromiumVersion()
    val inUse = JSONArray()
    listInstalled().forEach { inUse.put(it.optString("id")) }
    val updates = extensionUpdates()
    return JSONObject()
        .put("latest_version", version)
        .put("cached_versions", JSONArray().put(
            JSONObject()
                .put("version", version)
                .put("size_bytes", 0)
                .put("in_use_by", inUse)))
        .put("update_available", false)
        .put("extension_update_available", updates.length() > 0)
        .put("extension_updates", updates)
        .put("offline", offline)
        .put("error", error ?: JSONObject.NULL)
        .put("data_dir", dataDir.absolutePath)
        .put("platform", "android")
  }

  /** The Chromium engine is bundled with the platform; the updatable part
   *  here is each installed game's extensions (re-downloaded when the
   *  catalog's pinned copy changed), exactly like the desktop check. */
  private fun updateRuntimes(): JSONObject {
    // Only hold the background keep-alive while there is actually an
    // extension to download; the startup check with nothing to update stays
    // a quick read-only check.
    val hasDownloads = extensionUpdates().length() > 0
    return if (hasDownloads) {
      DownloadTracker.track(context) { updateRuntimesInternal() }
    } else {
      updateRuntimesInternal()
    }
  }

  private fun updateRuntimesInternal(): JSONObject {
    var failure: Exception? = null
    for (installed in listInstalled()) {
      val exts = installed.optJSONArray("extensions") ?: continue
      val dir = gameDirOf(installed)
      dir.mkdirs()
      for (i in 0 until exts.length()) {
        val ext = exts.optJSONObject(i) ?: continue
        try {
          ExtensionRuntime.ensureDownloaded(
              dir,
              ext,
              fetch = { url, onBytes -> httpGetBytes(url, onBytes) },
              onProgress = { stage, downloaded, total, message ->
                emitProgress(
                    "extension",
                    installed.optString("id"),
                    ext.optString("id"),
                    stage,
                    downloaded,
                    total,
                    message)
              },
          )
        } catch (error: Exception) {
          failure = error
        }
      }
      ExtensionRuntime.pruneRemoved(dir, exts)
    }
    return runtimeStatus(error = failure?.message, offline = failure != null)
  }

  /* ------------------------------ updater ------------------------------ */

  private fun versionParts(version: String): List<Long> =
      version.trim().trimStart('v', 'V').split('.').map { segment ->
        segment.takeWhile { it.isDigit() }.toLongOrNull() ?: 0L
      }

  private fun isNewer(latest: String, current: String): Boolean {
    val a = versionParts(latest)
    val b = versionParts(current)
    for (i in 0 until maxOf(a.size, b.size)) {
      val diff = (a.getOrElse(i) { 0L }) - (b.getOrElse(i) { 0L })
      if (diff > 0) return true
      if (diff < 0) return false
    }
    return false
  }

  private fun releaseIsForced(name: String, body: String): Boolean {
    val title = name.lowercase()
    val notes = body.lowercase()
    return title.contains("forced") ||
        notes.contains("[forced]") ||
        notes.contains("forced-update") ||
        notes.contains("<!-- forced")
  }

  private fun releaseIsForced(release: JSONObject): Boolean =
      release.optBoolean("forced_hint", false) ||
          releaseIsForced(release.optString("name"), release.optString("body"))

  private fun releaseVersion(tag: String): String = tag.trim().trimStart('v', 'V')

  /**
   * Any published release newer than `current` and not newer than `latest`
   * marked forced keeps the update forced even after a later non-forced
   * release becomes the latest one.
   */
  private fun forcedReleaseSince(releases: JSONArray, current: String, latest: String): Boolean {
    for (i in 0 until releases.length()) {
      val release = releases.optJSONObject(i) ?: continue
      if (release.optBoolean("draft", false) || release.optBoolean("prerelease", false)) continue
      val version = releaseVersion(release.optString("tag_name"))
      if (version.isEmpty() || !isNewer(version, current)) continue
      if (isNewer(version, latest)) continue
      if (releaseIsForced(release)) return true
    }
    return false
  }

  private fun checkForUpdate(): JSONObject {
    val connection =
        openConnection("https://api.github.com/repos/HKHOP/webgames-store/releases?per_page=100")
    val body: String
    try {
      connection.setRequestProperty("Accept", "application/vnd.github+json")
      val code = connection.responseCode
      if (code == 404) throw IllegalStateException("No releases have been published yet.")
      if (code == 403 || code == 429) {
        throw IllegalStateException("GitHub's public release API is rate-limited right now.")
      }
      if (code !in 200..299) throw IllegalStateException("GitHub returned HTTP $code.")
      body = connection.inputStream.bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
    } finally {
      connection.disconnect()
    }
    val releases = JSONArray(body)
    var release: JSONObject? = null
    for (i in 0 until releases.length()) {
      val candidate = releases.optJSONObject(i) ?: continue
      if (candidate.optBoolean("draft", false) || candidate.optBoolean("prerelease", false)) continue
      release = candidate
      break
    }
    val latestRelease = release ?: throw IllegalStateException("No releases have been published yet.")
    val current = appVersion()
    val latest = releaseVersion(latestRelease.optString("tag_name"))
    val available = latest.isNotEmpty() && isNewer(latest, current)
    val forced =
        available &&
            (releaseIsForced(latestRelease) || forcedReleaseSince(releases, current, latest))
    var assetName = ""
    var assetUrl = ""
    var assetSize = 0L
    val assets = latestRelease.optJSONArray("assets") ?: JSONArray()
    var best: JSONObject? = null
    for (i in 0 until assets.length()) {
      val asset = assets.optJSONObject(i) ?: continue
      val name = asset.optString("name")
      if (!name.lowercase().endsWith(".apk")) continue
      if (best == null || name.lowercase().contains("android")) best = asset
    }
    if (best != null) {
      assetName = best.optString("name")
      assetUrl = best.optString("browser_download_url")
      assetSize = best.optLong("size", 0)
    }
    return JSONObject()
        .put("current_version", current)
        .put("latest_version", latest.ifEmpty { latestRelease.optString("tag_name").trim() })
        .put("available", available)
        .put("forced", forced)
        .put("notes", latestRelease.optString("body"))
        .put("published_at", latestRelease.optString("published_at"))
        .put("release_url", latestRelease.optString("html_url"))
        .put("asset_name", assetName)
        .put("asset_url", assetUrl)
        .put("asset_size", assetSize)
        .put("platform", "android")
  }

  private fun installUpdate() {
    DownloadTracker.track(context) { installUpdateInternal() }
  }

  private fun installUpdateInternal() {
    val info = checkForUpdate()
    val latest = info.optString("latest_version")
    if (!info.optBoolean("available")) {
      throw IllegalStateException("WebGames Store ${info.optString("current_version")} is already up to date.")
    }
    val url = info.optString("asset_url").trim()
    if (url.isEmpty()) {
      throw IllegalStateException("This release has no APK for Android.")
    }
    // Only ever download from GitHub release hosts (never a frontend URL).
    val parsed = URL(url)
    if (parsed.protocol != "https" ||
        parsed.host !in setOf("github.com", "api.github.com", "objects.githubusercontent.com")) {
      throw IllegalStateException("The update download URL is not a trusted GitHub URL.")
    }

    val updatesDir = File(context.cacheDir, "updates").apply { mkdirs() }
    val file = File(updatesDir, "WebGames_Store_$latest.apk")
    val expectedSize = info.optLong("asset_size", 0)
    emitProgress("update", null, latest, "downloading", 0, expectedSize.takeIf { it > 0 },
        "Downloading WebGames Store $latest")
    var lastEmit = 0L
    val connection = openConnection(url)
    try {
      val code = connection.responseCode
      if (code !in 200..299) throw IllegalStateException("Update download failed: HTTP $code.")
      var downloaded = 0L
      FileOutputStream(file).use { out ->
        val buffer = ByteArray(64 * 1024)
        connection.inputStream.use { input ->
          while (true) {
            val read = input.read(buffer)
            if (read < 0) break
            out.write(buffer, 0, read)
            downloaded += read
            if (System.currentTimeMillis() - lastEmit >= 200) {
              lastEmit = System.currentTimeMillis()
              emitProgress("update", null, latest, "downloading", downloaded,
                  expectedSize.takeIf { it > 0 }, "Downloading WebGames Store $latest")
            }
          }
        }
      }
      if (expectedSize > 0 && file.length() != expectedSize) {
        val actualSize = file.length()
        file.delete()
        throw IllegalStateException(
            "Update download is incomplete ($actualSize of $expectedSize bytes) and was discarded.")
      }
    } finally {
      connection.disconnect()
    }

    // Android only lets an app prompt for its own update when the user has
    // allowed installs from this source; send them to that switch first.
    if (Build.VERSION.SDK_INT >= 26 && !context.packageManager.canRequestPackageInstalls()) {
      val settingsIntent =
          Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${context.packageName}"))
              .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      runOnUi(settingsIntent)
      throw IllegalStateException(
          "Allow WebGames Store to install apps in Android Settings, then tap Download & install again.")
    }
    emitProgress("update", null, latest, "installing", 0, null,
        "Opening the Android installer for WebGames Store $latest…")
    val installIntent =
        Intent(Intent.ACTION_VIEW).apply {
          setDataAndType(
              UpdateFileProvider.uriFor(context, file), "application/vnd.android.package-archive")
          addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
    runOnUi(installIntent)
  }

  private fun runOnUi(intent: Intent) {
    val activity = context as? Activity
    if (activity != null) {
      activity.runOnUiThread { context.startActivity(intent) }
    } else {
      context.startActivity(intent)
    }
  }

  /* ------------------------------ caches ------------------------------ */

  private fun clearCaches(): JSONObject {
    var freed = 0L
    listOf(cacheFile, linkCacheFile).forEach { file ->
      if (file.isFile) {
        freed += file.length()
        file.delete()
      }
    }
    listOf(File(context.cacheDir, "updates"), File(dataDir, "updates")).forEach { dir ->
      if (dir.isDirectory) {
        dir.walkBottomUp().forEach { entry ->
          if (entry.isFile) freed += entry.length()
          entry.delete()
        }
      }
    }
    return JSONObject().put("bytes_freed", freed)
  }
}
