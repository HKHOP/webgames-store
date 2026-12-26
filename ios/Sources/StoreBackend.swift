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

  private let fm = FileManager.default
  private let lock = NSRecursiveLock()
  private let defaultCatalog =
    "https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog.json"

  private var dataDir: URL {
    (try? fm.url(for: .documentDirectory, in: .userDomainMask, appropriateFor: nil, create: true))
      ?? fm.temporaryDirectory
  }

  private var gamesDir: URL { dataDir.appendingPathComponent("games", isDirectory: true) }
  private var cacheFile: URL { dataDir.appendingPathComponent("catalog-cache.json") }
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
    case "get_app_settings", "set_dedicated_graphics":
      return ["dedicated_graphics": false, "hybrid_graphics": false]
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
      return NSNull()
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
    return [
      "games": cached["games"] ?? [[String: Any]](),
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
        return [
          "games": cached["games"] ?? [[String: Any]](),
          "sources": sources,
          "offline": true,
          "fetched_at": cached["fetched_at"] ?? 0,
        ]
      }
      throw StoreError.message("Could not load the catalog: \(failure.localizedDescription)")
    }

    let games = order.compactMap { merged[$0] }
    let fetchedAt = Int(Date().timeIntervalSince1970)
    if let data = try? JSONSerialization.data(withJSONObject: ["fetched_at": fetchedAt, "games": games])
    {
      try? data.write(to: cacheFile, options: .atomic)
    }
    syncInstalled(games)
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
    if let size = (try? fm.attributesOfItem(atPath: cacheFile.path))?[.size] as? Int {
      freed += size
    }
    try? fm.removeItem(at: cacheFile)
    return ["bytes_freed": freed]
  }
}
