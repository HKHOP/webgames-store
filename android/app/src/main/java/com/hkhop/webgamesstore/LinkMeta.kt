package com.hkhop.webgamesstore

import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.URL

/**
 * Link-preview metadata for catalog entries: the Open Graph / Twitter Card /
 * favicon / web-app-manifest data of each game's page, cached on disk for
 * 7 days. This mirrors desktop's `linkmeta.rs`: catalog `icon`/`preview`
 * are manual overrides and always win; fetched data only fills the gaps
 * (preview image, app icon, description).
 */
object LinkMeta {
  const val CACHE_TTL_SECS = 7L * 24 * 60 * 60
  const val MAX_HTML_BYTES = 768 * 1024
  const val BROWSER_USER_AGENT =
      "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36"

  data class Meta(
      val title: String = "",
      val description: String = "",
      val image: String = "",
      val favicon: String = "",
      val manifest: String = "",
      val pwaIcon: String = "",
  ) {
    fun isEmpty(): Boolean =
        title.isEmpty() && description.isEmpty() && image.isEmpty() && favicon.isEmpty() && pwaIcon.isEmpty()
  }

  data class Cached(
      val fetchedAt: Long = 0,
      val title: String = "",
      val description: String = "",
      val image: String = "",
      val favicon: String = "",
      val pwaIcon: String = "",
      val manifestChecked: Boolean = false,
  ) {
    fun toMeta(): Meta = Meta(title, description, image, favicon, "", pwaIcon)
  }

  fun loadCache(file: File): MutableMap<String, Cached> {
    if (!file.isFile) return HashMap()
    val entries = HashMap<String, Cached>()
    try {
      val root = JSONObject(file.readText())
      val obj = root.optJSONObject("entries") ?: return entries
      for (key in obj.keys()) {
        val e = obj.optJSONObject(key) ?: continue
        entries[key] = Cached(
            fetchedAt = e.optLong("fetched_at", 0),
            title = e.optString("title"),
            description = e.optString("description"),
            image = e.optString("image"),
            favicon = e.optString("favicon"),
            pwaIcon = e.optString("pwa_icon"),
            manifestChecked = e.optBoolean("manifest_checked", false),
        )
      }
    } catch (_: Exception) {}
    return entries
  }

  fun saveCache(file: File, entries: Map<String, Cached>) {
    val obj = JSONObject()
    for ((url, e) in entries) {
      obj.put(
          url,
          JSONObject()
              .put("fetched_at", e.fetchedAt)
              .put("title", e.title)
              .put("description", e.description)
              .put("image", e.image)
              .put("favicon", e.favicon)
              .put("pwa_icon", e.pwaIcon)
              .put("manifest_checked", e.manifestChecked))
    }
    try {
      file.writeText(JSONObject().put("entries", obj).toString())
    } catch (_: Exception) {}
  }

  fun isFresh(entry: Cached, now: Long): Boolean =
      entry.manifestChecked && entry.fetchedAt > 0 && now - entry.fetchedAt < CACHE_TTL_SECS

  fun resolveUrl(base: String, raw: String): String {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return ""
    return try {
      val joined = URL(URL(base), trimmed)
      if (joined.protocol == "http" || joined.protocol == "https") joined.toString() else ""
    } catch (error: Exception) {
      if (trimmed.startsWith("https://") || trimmed.startsWith("http://")) trimmed else ""
    }
  }

  fun decodeEntities(input: String): String {
    val out = StringBuilder()
    var rest = input
    while (true) {
      val idx = rest.indexOf('&')
      if (idx < 0) {
        out.append(rest)
        return out.toString()
      }
      out.append(rest, 0, idx)
      rest = rest.substring(idx)
      val end = rest.indexOf(';')
      if (end < 0) {
        out.append(rest)
        return out.toString()
      }
      val entity = rest.substring(1, end)
      val decoded: Char? =
          when {
            entity.startsWith("#x") || entity.startsWith("#X") ->
                entity.substring(2).toIntOrNull(16)?.let { if (it in 0..0x10FFFF) Character.toChars(it).firstOrNull() else null }
            entity.startsWith("#") -> entity.substring(1).toIntOrNull()?.let { if (it in 0..0x10FFFF) Character.toChars(it).firstOrNull() else null }
            entity == "amp" -> '&'
            entity == "lt" -> '<'
            entity == "gt" -> '>'
            entity == "quot" -> '"'
            entity == "apos" -> '\''
            entity == "nbsp" -> ' '
            else -> null
          }
      if (decoded != null) {
        out.append(decoded)
        rest = rest.substring(end + 1)
      } else {
        out.append('&')
        rest = rest.substring(1)
      }
    }
  }

  private fun normalizeText(input: String): String = input.split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")

  private fun truncateChars(input: String, maxChars: Int): String {
    if (input.length <= maxChars) return input
    return input.take(maxChars - 1).trimEnd() + "…"
  }

  private val attrRegex = Regex("""([a-zA-Z][a-zA-Z0-9_-]*)\s*(?:=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?""")
  private val metaTagRegex = Regex("""<meta\b(?:[^>"']|"[^"]*"|'[^']*')*>""", RegexOption.IGNORE_CASE)
  private val linkTagRegex = Regex("""<link\b(?:[^>"']|"[^"]*"|'[^']*')*>""", RegexOption.IGNORE_CASE)
  private val titleRegex = Regex("""(?s)<title\b(?:[^>"']|"[^"]*"|'[^']*')*>(.*?)</title\s*>""", RegexOption.IGNORE_CASE)

  private fun parseAttrs(tag: String): Map<String, String> {
    val attrs = HashMap<String, String>()
    for (match in attrRegex.findAll(tag)) {
      val name = match.groupValues[1].lowercase()
      if (name == "meta" || name == "link") continue
      val value =
          match.groups[2]?.value ?: match.groups[3]?.value ?: match.groups[4]?.value ?: continue
      attrs.putIfAbsent(name, decodeEntities(value))
    }
    return attrs
  }

  private fun iconScore(attrs: Map<String, String>, isAppleIcon: Boolean): Int {
    val kind = attrs["type"]?.lowercase() ?: ""
    var score = if (isAppleIcon) 0 else 200
    if (kind.contains("svg")) score -= 150 else if (kind.contains("png")) score += 40 else if (kind.contains("icon")) score += 10
    val sizes = attrs["sizes"] ?: ""
    for (token in sizes.split(Regex("\\s+"))) {
      if (token.equals("any", ignoreCase = true)) continue
      val width = token.split('x', 'X').firstOrNull()?.toIntOrNull() ?: 0
      score += width.coerceAtMost(256)
    }
    return score
  }

  fun parseMetadata(html: String, baseUrl: String): Meta {
    var ogImage = ""
    var ogImageSecure = ""
    var twitterImage = ""
    var itemImage = ""
    var linkImage = ""
    var ogDescription = ""
    var twitterDescription = ""
    var metaDescription = ""
    var itemDescription = ""
    var ogTitle = ""
    var twitterTitle = ""
    var manifest = ""
    val iconCandidates = ArrayList<Pair<Int, String>>()

    for (match in metaTagRegex.findAll(html)) {
      val attrs = parseAttrs(match.value)
      val content = attrs["content"]?.trim().orEmpty()
      if (content.isEmpty()) continue
      val keys = listOfNotNull(attrs["property"], attrs["name"], attrs["itemprop"]).map { it.trim() }
      for (key in keys) {
        when (key) {
          "og:image", "og:image:url" -> if (ogImage.isEmpty()) ogImage = content
          "og:image:secure_url" -> if (ogImageSecure.isEmpty()) ogImageSecure = content
          "twitter:image", "twitter:image:src" -> if (twitterImage.isEmpty()) twitterImage = content
          "image" -> if (itemImage.isEmpty()) itemImage = content
          "og:description" -> if (ogDescription.isEmpty()) ogDescription = content
          "twitter:description" -> if (twitterDescription.isEmpty()) twitterDescription = content
          "description" -> if (metaDescription.isEmpty()) metaDescription = content
          "og:title" -> if (ogTitle.isEmpty()) ogTitle = content
          "twitter:title" -> if (twitterTitle.isEmpty()) twitterTitle = content
        }
      }
      if (attrs["itemprop"]?.trim().equals("description", ignoreCase = true) && itemDescription.isEmpty()) {
        itemDescription = content
      }
    }

    for (match in linkTagRegex.findAll(html)) {
      val attrs = parseAttrs(match.value)
      val rel = attrs["rel"] ?: continue
      val href = attrs["href"] ?: continue
      val tokens = rel.split(Regex("\\s+")).map { it.lowercase() }
      if (tokens.contains("image_src") && linkImage.isEmpty()) linkImage = href.trim()
      val isIcon = tokens.contains("icon")
      val isAppleIcon = tokens.any { it.startsWith("apple-touch-icon") }
      if (tokens.contains("manifest") && manifest.isEmpty()) {
        manifest = resolveUrl(baseUrl, href)
      }
      if (isIcon || isAppleIcon) {
        val resolved = resolveUrl(baseUrl, href)
        if (resolved.isNotEmpty()) iconCandidates.add(iconScore(attrs, isAppleIcon) to resolved)
      }
    }

    val titleTag =
        titleRegex.find(html)?.let { normalizeText(decodeEntities(it.groupValues[1])) } ?: ""

    val image = resolveUrl(baseUrl, listOf(ogImage, ogImageSecure, twitterImage, linkImage, itemImage).firstOrNull { it.isNotBlank() } ?: "")
    val description = truncateChars(normalizeText(listOf(ogDescription, twitterDescription, metaDescription, itemDescription).firstOrNull { it.isNotBlank() } ?: ""), 600)
    val title = truncateChars(normalizeText(listOf(ogTitle, twitterTitle, titleTag).firstOrNull { it.isNotBlank() } ?: ""), 160)
    val favicon =
        iconCandidates.maxByOrNull { it.first }?.second ?: resolveUrl(baseUrl, "/favicon.ico")

    return Meta(title = title, description = description, image = image, favicon = favicon, manifest = manifest)
  }

  fun parseManifestIcon(manifestText: String, manifestUrl: String): String {
    val manifest =
        try {
          JSONObject(manifestText)
        } catch (error: Exception) {
          return ""
        }
    val icons = manifest.optJSONArray("icons") ?: return ""
    var bestScore = Int.MIN_VALUE
    var best = ""
    for (i in 0 until icons.length()) {
      val icon = icons.optJSONObject(i) ?: continue
      val src = icon.optString("src")
      if (src.isEmpty()) continue
      val resolved = resolveUrl(manifestUrl, src)
      if (resolved.isEmpty()) continue
      val kind = icon.optString("type").lowercase()
      val purpose = icon.optString("purpose").lowercase()
      if (purpose.contains("monochrome")) continue
      val sizes = icon.optString("sizes")
      var score = 0
      if (kind.contains("png")) score += 40 else if (kind.contains("svg")) score -= 20 else if (kind.contains("webp")) score += 10
      if (purpose.contains("any")) score += 30 else if (purpose.contains("maskable")) score += 10
      val maxSize =
          sizes.split(Regex("\\s+")).mapNotNull { token -> token.split('x', 'X').firstOrNull()?.toIntOrNull() }.maxOrNull() ?: 0
      score += if (maxSize in 192..256) 300 else maxSize.coerceAtMost(256)
      if (score > bestScore) {
        bestScore = score
        best = resolved
      }
    }
    return best
  }
}
