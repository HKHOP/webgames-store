import Foundation

enum StoreError: LocalizedError {
  case message(String)

  var errorDescription: String? {
    switch self {
    case .message(let message): return message
    }
  }
}

/// Mobile backend of the store: the catalog URLs fetch and cache, and installed
/// games kept as `games/<folder>/game.json` in the app's documents folder. The
/// iOS app uses WKWebView, so no Chromium runtime, extensions or shortcuts are
/// involved.
final class StoreBackend {
  static let shared = StoreBackend()

  /// Fired (on the main queue) when background link-metadata enrichment
  /// lands in the cache, so the store can re-read it. Set by the UI layer.
  var onCatalogEnriched: (() -> Void)?

  private let fm = FileManager.default
  private let lock = NSRecursiveLock()
  private var enriching = false
  private let defaultCatalog =
    "https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog.json"

  private var dataDir: URL {
    (try? fm.url(for: .documentDirectory, in: .userDomainMask, appropriateFor: nil, create: true))
      ?? fm.temporaryDirectory
  }

  private var gamesDir: URL { dataDir.appendingPathComponent("games", isDirectory: true) }
  private var cacheFile: URL { dataDir.appendingPathComponent("catalog-cache.json") }
  private var linkCacheFile: URL { dataDir.appendingPathComponent("link-preview-cache.json") }
  private var sourcesFile: URL { dataDir.appendingPathComponent("catalog-sources.json") }

  func handle(_ command: String, _ args: [String: Any], controller: StoreController?) throws
    -> Any?
  {
    lock.lock()
    defer { lock.unlock() }

    switch command {
    case "get_platform":
      return "ios"
    case "get_app_version":
      return Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0"
    case "get_app_settings", "set_dedicated_graphics", "set_play_without_asset_download":
      return [
        "dedicated_graphics": false,
        "hybrid_graphics": false,
        "play_without_asset_download": false,
      ]
    case "get_catalog_sources":
      return catalogSources()
    case "save_catalog_sources":
      return try saveCatalogSources(args)
    case "load_cached_catalog":
      return loadCachedCatalog()
    case "load_catalog":
      return try loadCatalog()
    case "list_installed":
      return listInstalled()
    case "install_game":
      return try installGame(args["gameId"] as? String ?? "")
    case "uninstall_game":
      try uninstallGame(args["gameId"] as? String ?? "")
      return NSNull()
    case "launch_game":
      return try launchGame(args["gameId"] as? String ?? "")
    case "open_game_view":
      controller?.openGame(args["url"] as? String ?? "")
      return NSNull()
    case "close_game_view":
      controller?.closeGame()
      return NSNull()
    case "running_games":
      return [String]()
    case "close_game":
      return NSNull()
    case "refresh_game_metadata":
      return try refreshGameMetadata(args["gameId"] as? String ?? "")
    case "get_runtime_status", "update_runtimes":
      // No downloadable Chromium on iOS: the engine is WebKit, in the OS.
      return [
        "latest_version": "",
        "cached_versions": [[String: Any]](),
        "update_available": false,
        "extension_update_available": false,
        "extension_updates": [[String: Any]](),
        "offline": false,
        "error": "",
        "data_dir": dataDir.path,
        "platform": "ios",
      ]
    case "clear_caches":
      return clearCaches()
    default:
      throw StoreError.message("Unknown command: \(command)")
    }
  }

  /* ------------------------------ catalog ------------------------------ */

  private func validSource(_ url: String) -> Bool {
    url.hasPrefix("https://") || url.hasPrefix("http://")
  }

  private func catalogSources() -> [String] {
    guard let data = try? Data(contentsOf: sourcesFile),
      let array = try? JSONSerialization.jsonObject(with: data) as? [String]
    else { return [defaultCatalog] }
    let list = array.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter(validSource)
    return list.isEmpty ? [defaultCatalog] : list
  }

  private func saveCatalogSources(_ args: [String: Any]) throws -> [String] {
    let raw = args["sources"] as? [String] ?? []
    var seen = Set<String>()
    var list: [String] = []
    for source in raw {
      let trimmed = source.trimmingCharacters(in: .whitespacesAndNewlines)
      guard validSource(trimmed), isHttpsOrHttp(trimmed), seen.insert(trimmed).inserted else {
        continue
      }
      list.append(trimmed)
    }
    let result = list.isEmpty ? [defaultCatalog] : list
    let data = try JSONSerialization.data(withJSONObject: result)
    try data.write(to: sourcesFile, options: .atomic)
    return result
  }

  private func isHttpsOrHttp(_ url: String) -> Bool { validSource(url) }

  private func readCache() -> [String: Any]? {
    guard let data = try? Data(contentsOf: cacheFile) else { return nil }
    return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
  }

  private func loadCachedCatalog() -> Any? {
    guard let cached = readCache() else { return nil }
    var games = cached["games"] as? [[String: Any]] ?? []
    applyCachedMeta(&games)
    return [
      "games": games,
      "sources": catalogSources(),
      "offline": false,
      "fetched_at": cached["fetched_at"] ?? 0,
    ]
  }

  private func loadCatalog() throws -> [String: Any] {
    let sources = catalogSources()
    let cached = readCache()
    var merged: [String: [String: Any]] = [:]
    var order: [String] = []
    var failure: Error?

    for source in sources {
      do {
        let root =
          try JSONSerialization.jsonObject(with: try httpGet(source)) as? [String: Any] ?? [:]
        let games = root["games"] as? [[String: Any]] ?? []
        for game in games {
          let id = (game["id"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
          if id.isEmpty || merged[id] != nil { continue }
          merged[id] = game
          order.append(id)
        }
      } catch {
        failure = error
      }
    }

    if merged.isEmpty, let failure = failure {
      if let cached = cached {
        var games = cached["games"] as? [[String: Any]] ?? []
        applyCachedMeta(&games)
        return [
          "games": games,
          "sources": sources,
          "offline": true,
          "fetched_at": cached["fetched_at"] ?? 0,
        ]
      }
      throw StoreError.message("Could not load the catalog: \(failure.localizedDescription)")
    }

    var games = order.compactMap { merged[$0] }
    // Cached link metadata only (disk, no network); fresh page fetches
    // happen in the background pass spawned below.
    applyCachedMeta(&games)
    let fetchedAt = Int(Date().timeIntervalSince1970)
    if let data = try? JSONSerialization.data(withJSONObject: ["fetched_at": fetchedAt, "games": games])
    {
      try? data.write(to: cacheFile, options: .atomic)
    }
    syncInstalled(games)
    spawnEnrichment(games)
    return [
      "games": games,
      "sources": sources,
      "offline": false,
      "fetched_at": fetchedAt,
    ]
  }

  private func httpGet(_ url: String) throws -> Data {
    guard let parsed = URL(string: url) else {
      throw StoreError.message("Invalid catalog URL: \(url)")
    }
    var request = URLRequest(url: parsed)
    request.timeoutInterval = 20
    request.setValue("WebGames Store iOS", forHTTPHeaderField: "User-Agent")

    let semaphore = DispatchSemaphore(value: 0)
    var result: Data?
    var error: Error?
    URLSession.shared.dataTask(with: request) { data, response, taskError in
      if let taskError = taskError {
        error = taskError
      } else if let http = response as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
        error = StoreError.message("HTTP \(http.statusCode) for \(url)")
      } else {
        result = data
      }
      semaphore.signal()
    }.resume()
    semaphore.wait()

    if let error = error { throw error }
    guard let data = result else { throw StoreError.message("No data for \(url)") }
    return data
  }

  /* ------------------------------ link metadata ------------------------------ */

  private struct LinkMeta {
    var title: String = ""
    var description: String = ""
    var image: String = ""
    var favicon: String = ""
    var manifest: String = ""
    var pwaIcon: String = ""
    func isEmpty() -> Bool {
      title.isEmpty && description.isEmpty && image.isEmpty && favicon.isEmpty && pwaIcon.isEmpty
    }
  }

  private struct CachedLink {
    var fetchedAt: Int = 0
    var title: String = ""
    var description: String = ""
    var image: String = ""
    var favicon: String = ""
    var pwaIcon: String = ""
    var manifestChecked: Bool = false
    func toMeta() -> LinkMeta {
      LinkMeta(title: title, description: description, image: image, favicon: favicon, pwaIcon: pwaIcon)
    }
    func fresh(now: Int) -> Bool {
      manifestChecked && fetchedAt > 0 && now - fetchedAt < 7 * 24 * 60 * 60
    }
  }

  private func trimmed(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }

  /// Callers hold `lock` (handle() does; the background pass takes it).
  private func loadLinkCache() -> [String: CachedLink] {
    guard let data = try? Data(contentsOf: linkCacheFile),
      let root = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
      let entries = root["entries"] as? [String: [String: Any]]
    else { return [:] }
    var result: [String: CachedLink] = [:]
    for (url, e) in entries {
      result[url] = CachedLink(
        fetchedAt: e["fetched_at"] as? Int ?? 0,
        title: e["title"] as? String ?? "",
        description: e["description"] as? String ?? "",
        image: e["image"] as? String ?? "",
        favicon: e["favicon"] as? String ?? "",
        pwaIcon: e["pwa_icon"] as? String ?? "",
        manifestChecked: e["manifest_checked"] as? Bool ?? false)
    }
    return result
  }

  private func saveLinkCache(_ entries: [String: CachedLink]) {
    var obj: [String: Any] = [:]
    for (url, e) in entries {
      obj[url] = [
        "fetched_at": e.fetchedAt,
        "title": e.title,
        "description": e.description,
        "image": e.image,
        "favicon": e.favicon,
        "pwa_icon": e.pwaIcon,
        "manifest_checked": e.manifestChecked,
      ]
    }
    if let data = try? JSONSerialization.data(withJSONObject: ["entries": obj]) {
      try? data.write(to: linkCacheFile, options: .atomic)
    }
  }

  private func applyLinkMeta(_ game: inout [String: Any], _ meta: LinkMeta) {
    if trimmed(game["preview"] as? String ?? "").isEmpty, !trimmed(meta.image).isEmpty {
      game["preview"] = trimmed(meta.image)
    }
    let catalogIcon = trimmed(game["icon"] as? String ?? "")
    let chosen =
      !catalogIcon.isEmpty ? catalogIcon
      : !trimmed(meta.pwaIcon).isEmpty ? trimmed(meta.pwaIcon)
      : trimmed(meta.favicon)
    if !chosen.isEmpty { game["app_icon"] = chosen }
    if !trimmed(meta.description).isEmpty {
      game["description"] = trimmed(meta.description)
    }
  }

  private func applyCachedMeta(_ games: inout [[String: Any]], _ cache: [String: CachedLink]? = nil) {
    let entries = cache ?? loadLinkCache()
    if entries.isEmpty { return }
    for i in games.indices {
      if let cached = entries[games[i]["url"] as? String ?? ""] {
        applyLinkMeta(&games[i], cached.toMeta())
      }
    }
  }

  private func resolveURL(_ base: String, _ raw: String) -> String {
    let t = trimmed(raw)
    if t.isEmpty { return "" }
    if let b = URL(string: base), let joined = URL(string: t, relativeTo: b) {
      let abs = joined.absoluteURL
      if abs.scheme == "http" || abs.scheme == "https" { return abs.absoluteString }
    }
    if t.hasPrefix("https://") || t.hasPrefix("http://") { return t }
    return ""
  }

  private func decodeEntities(_ input: String) -> String {
    let chars = Array(input)
    var out = ""
    var i = 0
    while i < chars.count {
      if chars[i] != "&" {
        out.append(chars[i])
        i += 1
        continue
      }
      var semi = -1
      var j = i + 1
      while j < chars.count {
        if chars[j] == ";" {
          semi = j
          break
        }
        j += 1
      }
      if semi < 0 {
        out.append("&")
        i += 1
        continue
      }
      let entity = String(chars[(i + 1)..<semi])
      var decoded: Character?
      if entity.hasPrefix("#x") || entity.hasPrefix("#X") {
        if let v = UInt32(entity.dropFirst(2), radix: 16), let s = UnicodeScalar(v) {
          decoded = Character(s)
        }
      } else if entity.hasPrefix("#") {
        if let v = UInt32(entity.dropFirst()), let s = UnicodeScalar(v) {
          decoded = Character(s)
        }
      } else {
        decoded = [
          "amp": "&", "lt": "<", "gt": ">", "quot": "\"", "apos": "'", "nbsp": " ",
        ][entity].map { Character($0) }
      }
      if let d = decoded {
        out.append(d)
        i = semi + 1
      } else {
        out.append("&")
        i += 1
      }
    }
    return out
  }

  private func normalizeText(_ s: String) -> String {
    s.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
  }

  private func truncateChars(_ s: String, _ maxChars: Int) -> String {
    let chars = Array(s)
    if chars.count <= maxChars { return s }
    return String(chars[0..<(maxChars - 1)]).trimmingCharacters(in: .whitespacesAndNewlines) + "…"
  }

  private func regexMatches(_ pattern: String, in text: String) -> [NSTextCheckingResult] {
    guard let re = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]) else { return [] }
    return re.matches(in: text, range: NSRange(text.startIndex..<text.endIndex, in: text))
  }

  private func matchGroup(_ m: NSTextCheckingResult, _ index: Int, in text: String) -> String {
    guard index < m.numberOfRanges, let r = Range(m.range(at: index), in: text) else { return "" }
    return String(text[r])
  }

  private func parseAttrs(_ tag: String) -> [String: String] {
    var attrs: [String: String] = [:]
    let pattern = #"([a-zA-Z][a-zA-Z0-9_-]*)\s*(?:=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?"#
    for m in regexMatches(pattern, in: tag) {
      let name = matchGroup(m, 1, in: tag).lowercased()
      if name == "meta" || name == "link" || attrs[name] != nil { continue }
      var value: String?
      for g in 2...4 {
        let v = matchGroup(m, g, in: tag)
        if m.range(at: g).location != NSNotFound {
          value = v
          break
        }
      }
      if let value = value {
        attrs[name] = decodeEntities(value)
      }
    }
    return attrs
  }

  private func iconScore(_ attrs: [String: String], _ isAppleIcon: Bool) -> Int {
    let kind = (attrs["type"] ?? "").lowercased()
    var score = isAppleIcon ? 0 : 200
    if kind.contains("svg") { score -= 150 } else if kind.contains("png") { score += 40 } else if kind.contains("icon") { score += 10 }
    if let sizes = attrs["sizes"] {
      for token in sizes.split(whereSeparator: { $0.isWhitespace }) {
        if token.lowercased() == "any" { continue }
        let width = Int(token.split(separator: "x").first?.split(separator: "X").first ?? "") ?? 0
        score += min(width, 256)
      }
    }
    return score
  }

  private func parseMetadata(_ html: String, baseUrl: String) -> LinkMeta {
    var ogImage = "", ogImageSecure = "", twitterImage = "", itemImage = "", linkImage = ""
    var ogDescription = "", twitterDescription = "", metaDescription = "", itemDescription = ""
    var ogTitle = "", twitterTitle = "", manifest = ""
    var iconCandidates: [(Int, String)] = []

    for m in regexMatches(#"<meta\b(?:[^>"']|"[^"]*"|'[^']*')*>"#, in: html) {
      let attrs = parseAttrs(String(html[Range(m.range, in: html)!]))
      let content = trimmed(attrs["content"] ?? "")
      if content.isEmpty { continue }
      let keys = [attrs["property"], attrs["name"], attrs["itemprop"]].compactMap { $0 }.map { trimmed($0) }
      for key in keys {
        switch key {
        case "og:image", "og:image:url": if ogImage.isEmpty { ogImage = content }
        case "og:image:secure_url": if ogImageSecure.isEmpty { ogImageSecure = content }
        case "twitter:image", "twitter:image:src": if twitterImage.isEmpty { twitterImage = content }
        case "image": if itemImage.isEmpty { itemImage = content }
        case "og:description": if ogDescription.isEmpty { ogDescription = content }
        case "twitter:description": if twitterDescription.isEmpty { twitterDescription = content }
        case "description": if metaDescription.isEmpty { metaDescription = content }
        case "og:title": if ogTitle.isEmpty { ogTitle = content }
        case "twitter:title": if twitterTitle.isEmpty { twitterTitle = content }
        default: break
        }
      }
      if trimmed(attrs["itemprop"] ?? "").lowercased() == "description", itemDescription.isEmpty {
        itemDescription = content
      }
    }

    for m in regexMatches(#"<link\b(?:[^>"']|"[^"]*"|'[^']*')*>"#, in: html) {
      let attrs = parseAttrs(String(html[Range(m.range, in: html)!]))
      guard let rel = attrs["rel"], let href = attrs["href"] else { continue }
      let tokens = rel.split(whereSeparator: { $0.isWhitespace }).map { $0.lowercased() }
      if tokens.contains("image_src"), linkImage.isEmpty { linkImage = trimmed(href) }
      let isAppleIcon = tokens.contains { $0.hasPrefix("apple-touch-icon") }
      if tokens.contains("manifest"), manifest.isEmpty {
        manifest = resolveURL(baseUrl, href)
      }
      if tokens.contains("icon") || isAppleIcon {
        let resolved = resolveURL(baseUrl, href)
        if !resolved.isEmpty {
          iconCandidates.append((iconScore(attrs, isAppleIcon), resolved))
        }
      }
    }

    var titleTag = ""
    if let m = regexMatches(#"(?s)<title\b(?:[^>"']|"[^"]*"|'[^']*')*>(.*?)</title\s*>"#, in: html).first {
      titleTag = normalizeText(decodeEntities(matchGroup(m, 1, in: html)))
    }

    let image = resolveURL(baseUrl, [ogImage, ogImageSecure, twitterImage, linkImage, itemImage].first { !trimmed($0).isEmpty } ?? "")
    let description = truncateChars(normalizeText([ogDescription, twitterDescription, metaDescription, itemDescription].first { !trimmed($0).isEmpty } ?? ""), 600)
    let title = truncateChars(normalizeText([ogTitle, twitterTitle, titleTag].first { !trimmed($0).isEmpty } ?? ""), 160)
    let favicon = iconCandidates.max(by: { $0.0 < $1.0 })?.1 ?? resolveURL(baseUrl, "/favicon.ico")

    return LinkMeta(title: title, description: description, image: image, favicon: favicon, manifest: manifest)
  }

  private func parseManifestIcon(_ text: String, manifestUrl: String) -> String {
    guard let data = text.data(using: .utf8),
      let root = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
      let icons = root["icons"] as? [[String: Any]]
    else { return "" }
    var bestScore = Int.min
    var best = ""
    for icon in icons {
      guard let src = icon["src"] as? String, !src.isEmpty else { continue }
      let resolved = resolveURL(manifestUrl, src)
      if resolved.isEmpty { continue }
      let kind = (icon["type"] as? String ?? "").lowercased()
      let purpose = (icon["purpose"] as? String ?? "").lowercased()
      if purpose.contains("monochrome") { continue }
      var score = 0
      if kind.contains("png") { score += 40 } else if kind.contains("svg") { score -= 20 } else if kind.contains("webp") { score += 10 }
      if purpose.contains("any") { score += 30 } else if purpose.contains("maskable") { score += 10 }
      let sizes = icon["sizes"] as? String ?? ""
      let maxSize = sizes.split(whereSeparator: { $0.isWhitespace }).compactMap { token -> Int? in
        Int(token.split(separator: "x").first?.split(separator: "X").first ?? "")
      }.max() ?? 0
      score += (192...256).contains(maxSize) ? 300 : min(maxSize, 256)
      if score > bestScore {
        bestScore = score
        best = resolved
      }
    }
    return best
  }

  /// Fetch one page (capped) and return text + final URL, or nil on any
  /// failure / non-HTML response — like desktop's linkmeta::fetch.
  private func fetchPage(_ urlString: String, maxBytes: Int, requireHtml: Bool) -> (String, String)? {
    guard let url = URL(string: urlString) else { return nil }
    var request = URLRequest(url: url)
    request.timeoutInterval = 8
    request.setValue(
      "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36",
      forHTTPHeaderField: "User-Agent")
    request.setValue(
      requireHtml
        ? "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8"
        : "application/manifest+json,application/json,*/*;q=0.8",
      forHTTPHeaderField: "Accept")
    request.setValue("en-US,en;q=0.9", forHTTPHeaderField: "Accept-Language")

    let semaphore = DispatchSemaphore(value: 0)
    var resultData: Data?
    var resultResponse: URLResponse?
    var resultError: Error?
    URLSession.shared.dataTask(with: request) { data, response, error in
      resultData = data
      resultResponse = response
      resultError = error
      semaphore.signal()
    }.resume()
    semaphore.wait()

    if resultError != nil { return nil }
    guard let http = resultResponse as? HTTPURLResponse else { return nil }
    if !(200...299).contains(http.statusCode) { return nil }
    if requireHtml {
      let ct = (http.value(forHTTPHeaderField: "Content-Type") ?? "").lowercased()
      if !ct.isEmpty && !ct.contains("html") && !ct.contains("xml") { return nil }
    }
    guard let data = resultData, !data.isEmpty else { return nil }
    let capped = data.count > maxBytes ? Data(data.prefix(maxBytes)) : data
    let text = String(decoding: capped, as: UTF8.self)
    return (text, resultResponse?.url?.absoluteString ?? urlString)
  }

  private func fetchLinkMeta(_ url: String) -> LinkMeta? {
    guard let (html, finalUrl) = fetchPage(url, maxBytes: 768 * 1024, requireHtml: true) else { return nil }
    var meta = parseMetadata(html, baseUrl: finalUrl)
    if !meta.manifest.isEmpty,
      let (text, manifestUrl) = fetchPage(meta.manifest, maxBytes: 1024 * 1024, requireHtml: false)
    {
      meta.pwaIcon = parseManifestIcon(text, manifestUrl: manifestUrl)
    }
    return meta
  }

  private func mergeCachedLink(previous: CachedLink?, meta: LinkMeta, now: Int) -> CachedLink {
    func keep(_ new: String, _ old: String?) -> String { trimmed(new).isEmpty ? (old ?? "") : new }
    return CachedLink(
      fetchedAt: now,
      title: keep(meta.title, previous?.title),
      description: keep(meta.description, previous?.description),
      image: keep(meta.image, previous?.image),
      favicon: keep(meta.favicon, previous?.favicon),
      pwaIcon: keep(meta.pwaIcon, previous?.pwaIcon),
      manifestChecked: true)
  }

  private func spawnEnrichment(_ games: [[String: Any]]) {
    if games.isEmpty { return }
    lock.lock()
    if enriching {
      lock.unlock()
      return
    }
    enriching = true
    lock.unlock()
    DispatchQueue.global(qos: .utility).async { [weak self] in
      guard let self = self else { return }
      self.enrichBackground(games)
      self.lock.lock()
      self.enriching = false
      self.lock.unlock()
    }
  }

  private func enrichBackground(_ games: [[String: Any]]) {
    let now = Int(Date().timeIntervalSince1970)
    lock.lock()
    var cache = loadLinkCache()
    lock.unlock()

    var pending: [String] = []
    for game in games {
      let url = game["url"] as? String ?? ""
      if url.isEmpty { continue }
      if let entry = cache[url], entry.fresh(now: now) { continue }
      pending.append(url)
    }

    if !pending.isEmpty {
      // Fetch in small concurrent batches; httpGet-style semaphore waits
      // make each batch cheap on threads.
      for start in stride(from: 0, to: pending.count, by: 6) {
        let batch = Array(pending[start..<min(start + 6, pending.count)])
        let fetchLock = NSLock()
        var fetched: [(String, LinkMeta?)] = []
        DispatchQueue.concurrentPerform(iterations: batch.count) { index in
          let url = batch[index]
          let meta = fetchLinkMeta(url)
          fetchLock.lock()
          fetched.append((url, meta))
          fetchLock.unlock()
        }
        for (url, meta) in fetched {
          guard let meta = meta else { continue }
          if meta.isEmpty(), cache[url] == nil { continue }
          cache[url] = mergeCachedLink(previous: cache[url], meta: meta, now: now)
        }
      }
      lock.lock()
      saveLinkCache(cache)
      lock.unlock()
    }

    // Persist onto whatever catalog is cached now (a newer load may have
    // landed meanwhile), then tell the frontend to re-read it.
    lock.lock()
    guard var currentRoot = readCache() else {
      lock.unlock()
      return
    }
    var current = currentRoot["games"] as? [[String: Any]] ?? []
    applyCachedMeta(&current, cache)
    currentRoot["games"] = current
    if let data = try? JSONSerialization.data(withJSONObject: currentRoot) {
      try? data.write(to: cacheFile, options: .atomic)
    }
    syncInstalled(current)
    lock.unlock()
    onCatalogEnriched?()
  }

  private func refreshGameMetadata(_ id: String) throws -> [String: Any] {
    guard var game = catalogEntry(id) else {
      throw StoreError.message(
        "Game '\(id)' was not found in the catalog. Refresh the catalog and try again.")
    }
    let now = Int(Date().timeIntervalSince1970)
    let url = game["url"] as? String ?? ""
    var cache = loadLinkCache()
    let existing = cache[url]
    if existing == nil || !existing!.fresh(now: now) {
      if let meta = fetchLinkMeta(url), !(meta.isEmpty() && existing == nil) {
        cache[url] = mergeCachedLink(previous: existing, meta: meta, now: now)
        saveLinkCache(cache)
      }
    }
    if let cached = cache[url] {
      applyLinkMeta(&game, cached.toMeta())
    }
    if var root = readCache(), var games = root["games"] as? [[String: Any]] {
      for i in games.indices where (games[i]["id"] as? String) == id {
        games[i] = game
        break
      }
      root["games"] = games
      if let data = try? JSONSerialization.data(withJSONObject: root) {
        try? data.write(to: cacheFile, options: .atomic)
      }
    }
    syncInstalled([game])
    return game
  }

  /* ------------------------------ installed games ------------------------------ */

  private func listInstalled() -> [[String: Any]] {
    guard let folders = try? fm.contentsOfDirectory(at: gamesDir, includingPropertiesForKeys: nil)
    else { return [] }
    var result: [[String: Any]] = []
    for folder in folders {
      let meta = folder.appendingPathComponent("game.json")
      guard let data = try? Data(contentsOf: meta),
        let record = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
      else { continue }
      result.append(record)
    }
    return result
  }

  private func findInstalled(_ id: String) -> [String: Any]? {
    listInstalled().first { ($0["id"] as? String) == id }
  }

  private func catalogEntry(_ id: String) -> [String: Any]? {
    let games = readCache()?["games"] as? [[String: Any]] ?? []
    return games.first { ($0["id"] as? String) == id }
  }

  private func sanitizeFolderName(_ name: String) -> String {
    let invalid = CharacterSet(charactersIn: "\\/:*?\"<>|").union(.controlCharacters)
    var cleaned = name.components(separatedBy: invalid).joined(separator: "_")
    cleaned = cleaned.trimmingCharacters(in: .whitespacesAndNewlines)
    while cleaned.hasSuffix(".") { cleaned.removeLast() }
    if cleaned.isEmpty { return "game" }
    return String(cleaned.prefix(64))
  }

  private func uniqueFolderFor(_ entry: [String: Any], id: String) -> String {
    let base = sanitizeFolderName(entry["name"] as? String ?? id)
    var candidate = base
    var index = 2
    while true {
      let dir = gamesDir.appendingPathComponent(candidate)
      if !fm.fileExists(atPath: dir.path) { return candidate }
      if let existing = findInstalled(id), (existing["folder"] as? String) == candidate {
        return candidate
      }
      candidate = "\(base)-\(index)"
      index += 1
    }
  }

  private func installGame(_ id: String) throws -> [String: Any] {
    guard let entry = catalogEntry(id) else {
      throw StoreError.message(
        "Game '\(id)' was not found in the catalog. Refresh the catalog and try again.")
    }
    if let extensions = entry["extensions"] as? [[String: Any]], !extensions.isEmpty {
      let name = entry["name"] as? String ?? id
      throw StoreError.message(
        "\(name) needs browser extensions, which iOS/iPadOS does not support.")
    }

    try? fm.createDirectory(at: gamesDir, withIntermediateDirectories: true)
    let existing = findInstalled(id)
    let folder =
      (existing?["folder"] as? String).flatMap { $0.isEmpty ? nil : $0 }
      ?? uniqueFolderFor(entry, id: id)
    let dir = gamesDir.appendingPathComponent(folder)
    try fm.createDirectory(at: dir, withIntermediateDirectories: true)

    let now = Int(Date().timeIntervalSince1970)
    var record = entry
    record["folder"] = folder
    record["runtime_version"] = ""
    record["installed_at"] = existing?["installed_at"] as? Int ?? now
    if let last = existing?["last_launched_at"] as? Int { record["last_launched_at"] = last }

    let data = try JSONSerialization.data(withJSONObject: record)
    try data.write(to: dir.appendingPathComponent("game.json"), options: .atomic)
    return record
  }

  private func uninstallGame(_ id: String) throws {
    guard let installed = findInstalled(id) else {
      throw StoreError.message("Game '\(id)' is not installed.")
    }
    if let folder = installed["folder"] as? String, !folder.isEmpty {
      try? fm.removeItem(at: gamesDir.appendingPathComponent(folder))
    }
  }

  private func launchGame(_ id: String) throws -> String {
    guard var installed = findInstalled(id) else {
      throw StoreError.message("Game '\(id)' is not installed.")
    }
    let url = installed["url"] as? String ?? ""
    if url.isEmpty {
      throw StoreError.message("\(installed["name"] as? String ?? "This game") has no URL.")
    }
    installed["last_launched_at"] = Int(Date().timeIntervalSince1970)
    if let folder = installed["folder"] as? String, !folder.isEmpty {
      let meta = gamesDir.appendingPathComponent(folder).appendingPathComponent("game.json")
      if let data = try? JSONSerialization.data(withJSONObject: installed) {
        try? data.write(to: meta, options: .atomic)
      }
    }
    return url
  }

  private func syncInstalled(_ games: [[String: Any]]) {
    var byId: [String: [String: Any]] = [:]
    for game in games {
      if let id = game["id"] as? String { byId[id] = game }
    }
    for installed in listInstalled() {
      guard let id = installed["id"] as? String, let entry = byId[id],
        let folder = installed["folder"] as? String, !folder.isEmpty
      else { continue }
      var merged = entry
      merged["folder"] = folder
      merged["runtime_version"] = ""
      merged["installed_at"] = installed["installed_at"] as? Int ?? 0
      merged["last_launched_at"] = installed["last_launched_at"] as? Int ?? 0
      let meta = gamesDir.appendingPathComponent(folder).appendingPathComponent("game.json")
      if let data = try? JSONSerialization.data(withJSONObject: merged) {
        try? data.write(to: meta, options: .atomic)
      }
    }
  }

  private func clearCaches() -> [String: Any] {
    var freed = 0
    for file in [cacheFile, linkCacheFile] {
      if let size = (try? fm.attributesOfItem(atPath: file.path))?[.size] as? Int {
        freed += size
      }
      try? fm.removeItem(at: file)
    }
    return ["bytes_freed": freed]
  }
}
