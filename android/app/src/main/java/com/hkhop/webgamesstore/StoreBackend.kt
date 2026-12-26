package com.hkhop.webgamesstore

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.nio.charset.StandardCharsets

/**
 * The mobile backend of the store: catalog fetch/cache from the catalog URLs,
 * installed games as `games/<folder>/game.json` under the app's files folder.
 * Android uses the system WebView, so no Chromium runtime, extensions or
 * shortcuts are involved.
 */
class StoreBackend(private val context: Context) {
  private val dataDir: File = context.filesDir
  private val gamesDir = File(dataDir, "games")
  private val cacheFile = File(dataDir, "catalog-cache.json")
  private val sourcesFile = File(dataDir, "catalog-sources.json")
  private val defaultCatalog =
      "https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog.json"

  fun handle(command: String, args: JSONObject): Any? {
    return when (command) {
      "get_platform" -> "android"
      "get_app_version" -> appVersion()
      "get_app_settings", "set_dedicated_graphics" -> appSettings()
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
        GameView.open(args.optString("url"))
        JSONObject.NULL
      }
      "close_game_view" -> {
        GameView.close()
        JSONObject.NULL
      }
      "running_games" -> JSONArray()
      "close_game" -> JSONObject.NULL
      "refresh_game_metadata" -> JSONObject.NULL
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
      JSONObject().put("dedicated_graphics", false).put("hybrid_graphics", false)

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
    return JSONObject()
        .put("games", cached.optJSONArray("games") ?: JSONArray())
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
    val fetchedAt = System.currentTimeMillis() / 1000
    cacheFile.writeText(
        JSONObject().put("fetched_at", fetchedAt).put("games", games).toString())
    syncInstalled(games)
    return JSONObject()
        .put("games", games)
        .put("sources", JSONArray(sources))
        .put("offline", false)
        .put("fetched_at", fetchedAt)
  }

  private fun httpGet(url: String): String {
    val connection = URL(url).openConnection() as HttpURLConnection
    connection.connectTimeout = 15000
    connection.readTimeout = 20000
    connection.setRequestProperty("User-Agent", "WebGames Store Android")
    connection.instanceFollowRedirects = true
    try {
      val code = connection.responseCode
      if (code !in 200..299) throw IllegalStateException("HTTP $code for $url")
      return connection.inputStream.bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
    } finally {
      connection.disconnect()
    }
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

  private fun findInstalled(id: String): JSONObject? =
      listInstalled().firstOrNull { it.optString("id") == id }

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
    val entry =
        catalogEntry(id)
            ?: throw IllegalArgumentException(
                "Game '$id' was not found in the catalog. Refresh the catalog and try again.")
    val extensions = entry.optJSONArray("extensions")
    if (extensions != null && extensions.length() > 0) {
      throw IllegalArgumentException(
          "${entry.optString("name")} needs browser extensions, which Android does not support.")
    }

    gamesDir.mkdirs()
    val existing = findInstalled(id)
    val folder = existing?.optString("folder")?.takeIf { it.isNotEmpty() } ?: uniqueFolderFor(entry, id)
    val dir = File(gamesDir, folder)
    dir.mkdirs()

    val now = System.currentTimeMillis() / 1000
    val record = JSONObject(entry.toString())
    record.put("folder", folder)
    record.put("runtime_version", "")
    record.put("installed_at", existing?.optLong("installed_at", now) ?: now)
    existing?.optLong("last_launched_at")?.let { record.put("last_launched_at", it) }
    File(dir, "game.json").writeText(record.toString())
    return record
  }

  private fun uninstallGame(id: String) {
    val installed = findInstalled(id)
        ?: throw IllegalArgumentException("Game '$id' is not installed.")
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
      merged.put("runtime_version", "")
      merged.put("installed_at", installed.optLong("installed_at", 0))
      merged.put("last_launched_at", installed.optLong("last_launched_at", 0))
      if (folder.isNotEmpty()) {
        File(gamesDir, folder).resolve("game.json").writeText(merged.toString())
      }
    }
  }

  private fun clearCaches(): JSONObject {
    var freed = 0L
    listOf(cacheFile).forEach { file ->
      if (file.isFile) {
        freed += file.length()
        file.delete()
      }
    }
    return JSONObject().put("bytes_freed", freed)
  }
}
