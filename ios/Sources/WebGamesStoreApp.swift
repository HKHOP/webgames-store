import SwiftUI
import WebKit

@main
struct WebGamesStoreApp: App {
  var body: some Scene {
    WindowGroup {
      StoreScreen()
    }
  }
}

struct GameSession: Identifiable {
  let id = UUID()
  let url: URL
}

/// Owns the "open a game" state so the bridge (which runs off the main actor)
/// can present the full-screen game webview.
///
/// Heavy WebGL/WASM games (Rocket League, Among Us, …) crash mid-load on iOS
/// when the store page stays resident next to the game: iOS jetsams the
/// WebContent process under memory pressure and the game page is left dead.
/// So opening a game unloads the store page (it reloads on close), and the
/// game webview reloads itself when its content process is terminated.
final class StoreController: ObservableObject {
  @Published var game: GameSession?
  weak var storeWebView: WKWebView?
  var storeIndexURL: URL?

  init() {
    // Under memory pressure drop the HTTP caches (never persistent data:
    // game saves in localStorage/IndexedDB must survive).
    NotificationCenter.default.addObserver(
      forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: nil
    ) { _ in
      WKWebsiteDataStore.default().removeData(
        ofTypes: [WKWebsiteDataTypeDiskCache, WKWebsiteDataTypeMemoryCache],
        modifiedSince: Date.distantPast) {}
    }
  }

  func openGame(_ rawURL: String) {
    guard let url = URL(string: rawURL) else { return }
    DispatchQueue.main.async { [weak self] in
      // Free the store page's memory before the game loads — this is the
      // difference between a heavy game fitting in RAM and being jetsammed.
      self?.storeWebView?.stopLoading()
      self?.storeWebView?.loadHTMLString("", baseURL: nil)
      self?.game = GameSession(url: url)
    }
  }

  func closeGame() {
    DispatchQueue.main.async { [weak self] in
      self?.game = nil
      self?.reloadStore()
    }
  }

  /// Reloads the store page that was unloaded while a game was open.
  func reloadStore() {
    guard let index = storeIndexURL else { return }
    storeWebView?.loadFileURL(index, allowingReadAccessTo: index.deletingLastPathComponent())
  }
}

struct StoreScreen: View {
  @StateObject private var controller = StoreController()

  var body: some View {
    StoreWebView(controller: controller)
      .ignoresSafeArea()
      .background(Color(red: 0.027, green: 0.024, blue: 0.055).ignoresSafeArea())
      .fullScreenCover(item: $controller.game) { session in
        GameScreen(url: session.url)
      }
  }
}

/// Full-screen game browser: a top-level WKWebView over the store (game pages
/// refuse framing, so they cannot be an iframe), pinch zoom off, and no
/// chrome of its own — the game gets the whole screen. Leaving a game is
/// done by force-closing the app.
struct GameScreen: View {
  let url: URL

  var body: some View {
    GameWebView(url: url)
      .ignoresSafeArea()
      .background(Color.black.ignoresSafeArea())
      .statusBarHidden(true)
  }
}

struct GameWebView: UIViewRepresentable {
  let url: URL

  /// One process pool for every game view: a fresh pool per game keeps dead
  /// WebContent processes (and their RAM) around.
  static let processPool = WKProcessPool()

  func makeCoordinator() -> Coordinator { Coordinator() }

  func makeUIView(context: Context) -> WKWebView {
    let config = WKWebViewConfiguration()
    config.processPool = Self.processPool
    config.allowsInlineMediaPlayback = true
    config.mediaTypesRequiringUserActionForPlayback = []
    config.userContentController.addUserScript(
      WKUserScript(
        source: "window.__wgsGame = true;",
        injectionTime: .atDocumentStart, forMainFrameOnly: false))
    let view = WKWebView(frame: .zero, configuration: config)
    view.navigationDelegate = context.coordinator
    view.uiDelegate = context.coordinator
    view.scrollView.pinchGestureRecognizer?.isEnabled = false
    view.scrollView.bouncesZoom = false
    view.allowsLinkPreview = false
    view.backgroundColor = .white
    context.coordinator.targetURL = url
    view.load(URLRequest(url: url))
    return view
  }

  func updateUIView(_ uiView: WKWebView, context: Context) {
    context.coordinator.targetURL = url
  }

  static func dismantleUIView(_ uiView: WKWebView, coordinator: Coordinator) {
    uiView.stopLoading()
    uiView.navigationDelegate = nil
    uiView.uiDelegate = nil
    uiView.configuration.userContentController.removeAllUserScripts()
    uiView.loadHTMLString("", baseURL: nil)
  }

  final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate {
    var targetURL: URL?
    private var reloads = 0

    /// iOS killing the WebContent process under memory pressure is normal
    /// for heavy games, not fatal: reload the game instead of showing a
    /// dead white page. Capped so a genuinely unloadable page cannot loop.
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
      guard reloads < 5, let target = targetURL ?? webView.url else { return }
      reloads += 1
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { [weak webView] in
        webView?.load(URLRequest(url: target))
      }
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
      reloads = 0
    }

    func webView(
      _ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
      withError error: Error
    ) {
      guard reloads < 2, let target = targetURL else { return }
      reloads += 1
      DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) { [weak webView] in
        if webView?.url == nil { webView?.load(URLRequest(url: target)) }
      }
    }

    /// Popups (window.open) load in this same webview instead of needing a
    /// second WebContent process.
    func webView(
      _ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
      for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
      if let target = navigationAction.request.url {
        targetURL = target
        webView.load(navigationAction.request)
      }
      return nil
    }
  }
}

struct StoreWebView: UIViewRepresentable {
  @ObservedObject var controller: StoreController

  func makeCoordinator() -> Coordinator {
    Coordinator(controller: controller)
  }

  func makeUIView(context: Context) -> WKWebView {
    let config = WKWebViewConfiguration()
    config.processPool = GameWebView.processPool
    config.userContentController.add(context.coordinator, name: "wgs")
    let view = WKWebView(frame: .zero, configuration: config)
    view.scrollView.pinchGestureRecognizer?.isEnabled = false
    view.scrollView.bouncesZoom = false
    view.allowsLinkPreview = false
    view.isOpaque = false
    view.backgroundColor = UIColor(red: 0.027, green: 0.024, blue: 0.055, alpha: 1)
    context.coordinator.webView = view
    controller.storeWebView = view
    // Background link-metadata enrichment finished: tell the page so it
    // re-reads the enriched catalog cache (same event as desktop emits).
    StoreBackend.shared.onCatalogEnriched = { [weak controller] in
      DispatchQueue.main.async {
        controller?.storeWebView?.evaluateJavaScript(
          "window.__wgsEvent && window.__wgsEvent('catalog-enriched', null)",
          completionHandler: nil)
      }
    }
    if let index = Bundle.main.url(
      forResource: "index", withExtension: "html", subdirectory: "ui")
    {
      controller.storeIndexURL = index
      view.loadFileURL(index, allowingReadAccessTo: index.deletingLastPathComponent())
    }
    return view
  }

  func updateUIView(_ uiView: WKWebView, context: Context) {}

  final class Coordinator: NSObject, WKScriptMessageHandler {
    private let controller: StoreController
    weak var webView: WKWebView?

    init(controller: StoreController) {
      self.controller = controller
    }

    func userContentController(
      _ userContentController: WKUserContentController, didReceive message: WKScriptMessage
    ) {
      guard let body = message.body as? [String: Any],
        let command = body["command"] as? String
      else { return }
      let id = (body["id"] as? NSNumber)?.intValue ?? 0
      let args = body["args"] as? [String: Any] ?? [:]

      DispatchQueue.global(qos: .userInitiated).async { [weak self] in
        do {
          let value = try StoreBackend.shared.handle(command, args, controller: self?.controller)
          self?.reply(id: id, ok: true, value: value)
        } catch {
          self?.reply(id: id, ok: false, value: error.localizedDescription)
        }
      }
    }

    private func reply(id: Int, ok: Bool, value: Any?) {
      let payload = Self.json(value ?? NSNull()) ?? "null"
      let script =
        "window.__wgsResolve && window.__wgsResolve(\(id), \(ok ? "true" : "false"), \(payload))"
      DispatchQueue.main.async { [weak self] in
        self?.webView?.evaluateJavaScript(script, completionHandler: nil)
      }
    }

    static func json(_ value: Any) -> String? {
      if value is NSNull { return "null" }
      if let string = value as? String,
        let data = try? JSONSerialization.data(withJSONObject: [string]),
        let array = String(data: data, encoding: .utf8)
      {
        return String(array.dropFirst().dropLast())
      }
      guard JSONSerialization.isValidJSONObject(value),
        let data = try? JSONSerialization.data(withJSONObject: value)
      else { return nil }
      return String(data: data, encoding: .utf8)
    }
  }
}
