// Shared backend bridge for the UI.
//
// The same HTML/CSS/JS runs in four shells:
//   - Tauri (Windows / Linux desktop): window.__TAURI__ exists
//   - iOS / iPadOS (Swift WKWebView):  window.webkit.messageHandlers.wgs
//   - Android (Kotlin WebView):        window.WGSAndroid (@JavascriptInterface)
//   - a plain browser during UI work:  read-only stub
//
// Every shell exposes the same invoke(command, args) -> Promise<value> and
// listen(event, handler) -> Promise<unlisten> surface.
(function () {
  if (window.__TAURI__ && window.__TAURI__.core) {
    window.WGS = {
      invoke: (command, args) => window.__TAURI__.core.invoke(command, args),
      listen: (event, handler) => window.__TAURI__.event.listen(event, handler),
      shell: 'tauri',
    };
    return;
  }

  // iOS / iPadOS: async calls through a WKScriptMessageHandler named `wgs`,
  // answered by the Swift app calling window.__wgsResolve(id, ok, payload).
  if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.wgs) {
    const pending = new Map();
    let nextId = 1;
    window.__wgsResolve = (id, ok, payload) => {
      const entry = pending.get(Number(id));
      if (!entry) return;
      pending.delete(Number(id));
      if (ok) entry.resolve(payload);
      else entry.reject(new Error(payload || 'Command failed'));
    };
    const eventListeners = new Map();
    window.__wgsEvent = (name, payload) => {
      const handlers = eventListeners.get(name);
      if (handlers) handlers.forEach((handler) => handler({ payload }));
    };
    window.WGS = {
      invoke(command, args = {}) {
        return new Promise((resolve, reject) => {
          const id = nextId++;
          pending.set(id, { resolve, reject });
          window.webkit.messageHandlers.wgs.postMessage({ id, command, args: args || {} });
        });
      },
      listen: async (event, handler) => {
        if (!eventListeners.has(event)) eventListeners.set(event, new Set());
        eventListeners.get(event).add(handler);
        return () => {
          const handlers = eventListeners.get(event);
          if (handlers) handlers.delete(handler);
        };
      },
      shell: 'ios',
    };
    return;
  }

  // Android: synchronous @JavascriptInterface call returning a JSON envelope
  // { ok: true, value: ... } or { ok: false, error: "..." }. Backend progress
  // (extension downloads, APK updates) is pushed by the Kotlin side calling
  // window.__wgsProgress(payload).
  if (window.WGSAndroid) {
    const listeners = new Map();
    window.__wgsEvent = (name, payload) => {
      const handlers = listeners.get(name);
      if (handlers) handlers.forEach((handler) => handler({ payload }));
    };
    window.__wgsProgress = (payload) => window.__wgsEvent('store-progress', payload);
    window.WGS = {
      invoke(command, args = {}) {
        try {
          const res = JSON.parse(window.WGSAndroid.invoke(command, JSON.stringify(args || {})));
          if (res && res.ok) return Promise.resolve(res.value === undefined ? null : res.value);
          return Promise.reject(new Error((res && res.error) || 'Command failed'));
        } catch (error) {
          return Promise.reject(error instanceof Error ? error : new Error(String(error)));
        }
      },
      listen: async (event, handler) => {
        if (!listeners.has(event)) listeners.set(event, new Set());
        listeners.get(event).add(handler);
        return () => {
          const handlers = listeners.get(event);
          if (handlers) handlers.delete(handler);
        };
      },
      shell: 'android',
    };
    return;
  }

  // Plain browser: enough for layout/UI work on the desktop, with no backend.
  window.WGS = {
    invoke(command) {
      switch (command) {
        case 'get_platform':
          return Promise.resolve('web');
        case 'get_app_version':
          return Promise.resolve('web');
        case 'get_app_settings':
          return Promise.resolve({
            dedicated_graphics: false,
            hybrid_graphics: false,
            play_without_asset_download: false,
          });
        case 'get_catalog_sources':
        case 'list_installed':
        case 'running_games':
          return Promise.resolve([]);
        case 'load_cached_catalog':
          return Promise.resolve(null);
        case 'load_catalog':
          return Promise.resolve({ games: [], sources: [], offline: false, fetched_at: 0 });
        case 'clear_caches':
          return Promise.resolve({ bytes_freed: 0 });
        case 'skip_asset_download':
          return Promise.resolve(false);
        default:
          return Promise.reject(new Error(`${command} is not available in a browser`));
      }
    },
    listen: async () => () => {},
    shell: 'web',
  };
})();
