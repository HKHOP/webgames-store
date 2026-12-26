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
final class StoreController: ObservableObject {
  @Published var game: GameSession?

  func openGame(_ rawURL: String) {
    guard let url = URL(string: rawURL) else { return }
    DispatchQueue.main.async { self.game = GameSession(url: url) }
  }

  func closeGame() {
    DispatchQueue.main.async { self.game = nil }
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
/// refuse framing, so they cannot be an iframe), pinch zoom off, and a small
/// floating close button returning to the store.
struct GameScreen: View {
  let url: URL
  @Environment(\.dismiss) private var dismiss

  var body: some View {
    ZStack(alignment: .topLeading) {
      GameWebView(url: url).ignoresSafeArea()
      Button(action: { dismiss() }) {
        Text("✕")
          .font(.system(size: 18, weight: .semibold))
          .foregroundColor(.white)
          .frame(width: 44, height: 44)
          .background(Color.black.opacity(0.45))
          .clipShape(Circle())
      }
      .padding(.leading, 10)
      .padding(.top, 10)
      .accessibilityLabel("Close game")
    }
    .background(Color.black.ignoresSafeArea())
    .statusBarHidden(true)
  }
}

struct GameWebView: UIViewRepresentable {
  let url: URL

  func makeUIView(context: Context) -> WKWebView {
    let view = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
    view.scrollView.pinchGestureRecognizer?.isEnabled = false
    view.scrollView.bouncesZoom = false
    view.backgroundColor = .white
    view.load(URLRequest(url: url))
    return view
  }

  func updateUIView(_ uiView: WKWebView, context: Context) {}
}

struct StoreWebView: UIViewRepresentable {
  @ObservedObject var controller: StoreController

  func makeCoordinator() -> Coordinator {
    Coordinator(controller: controller)
  }

  func makeUIView(context: Context) -> WKWebView {
    let config = WKWebViewConfiguration()
    config.userContentController.add(context.coordinator, name: "wgs")
    let view = WKWebView(frame: .zero, configuration: config)
    view.scrollView.pinchGestureRecognizer?.isEnabled = false
    view.scrollView.bouncesZoom = false
    view.isOpaque = false
    view.backgroundColor = UIColor(red: 0.027, green: 0.024, blue: 0.055, alpha: 1)
    context.coordinator.webView = view
    if let index = Bundle.main.url(
      forResource: "index", withExtension: "html", subdirectory: "ui")
    {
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
        self?.webView?.evaluateJavaScript(script)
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
