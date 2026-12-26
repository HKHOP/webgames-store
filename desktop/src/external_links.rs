#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use std::fs;
use std::path::{Path, PathBuf};

const EXTENSION_DIR_NAME: &str = "external-links-ext";

const BRIDGE_JS: &str = r#"(() => {
  if (window.__wgsExternalBridge) return;
  window.__wgsExternalBridge = true;
  const channel = "wgs-open-external";
  window.addEventListener(channel, (event) => {
    const url = typeof event.detail === "string" ? event.detail : "";
    if (!/^https?:\/\//i.test(url)) return;
    try {
      const pending = chrome.runtime.sendMessage({ type: "wgs-open-external", url });
      if (pending && pending.catch) pending.catch(() => {});
    } catch (_) {}
  }, true);
})();"#;

const MAIN_JS: &str = r#"(() => {
  if (window.__wgsExternalLinks) return;
  window.__wgsExternalLinks = true;
  const channel = "wgs-open-external";
  const openExternal = (value) => {
    try {
      const url = new URL(String(value), document.baseURI || location.href);
      if (url.protocol !== "http:" && url.protocol !== "https:") return false;
      window.dispatchEvent(new CustomEvent(channel, { detail: url.href }));
      return true;
    } catch (_) {
      return false;
    }
  };
  const originalOpen = window.open;
  window.open = function (url, target) {
    const targetName = target == null ? "" : String(target).trim().toLowerCase();
    const sameContext = targetName === "_self" || targetName === "_top" || targetName === "_parent";
    if (!sameContext && url != null) {
      const text = String(url).trim();
      if (text && openExternal(text)) return null;
    }
    return originalOpen.apply(this, arguments);
  };
  const findLink = (event) => {
    const path = typeof event.composedPath === "function" ? event.composedPath() : [];
    for (const node of path) {
      if (node && node.nodeType === 1 && (node.tagName === "A" || node.tagName === "AREA") && node.href) {
        return node;
      }
    }
    let element = event.target;
    while (element && element.nodeType === 1) {
      if ((element.tagName === "A" || element.tagName === "AREA") && element.href) return element;
      element = element.parentElement;
    }
    return null;
  };
  const opensNewContext = (event, link) => {
    if (event.type === "auxclick") return event.button === 1;
    if (event.button !== 0) return false;
    if (event.ctrlKey || event.metaKey || event.shiftKey) return true;
    const target = (link.getAttribute("target") || "").trim().toLowerCase();
    return target !== "" && target !== "_self" && target !== "_top" && target !== "_parent";
  };
  const handleLink = (event) => {
    if (event.defaultPrevented) return;
    const link = findLink(event);
    if (!link || link.hasAttribute("download")) return;
    if (!opensNewContext(event, link)) return;
    if (openExternal(link.href)) {
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
    }
  };
  document.addEventListener("click", handleLink, true);
  document.addEventListener("auxclick", handleLink, true);
  document.addEventListener("submit", (event) => {
    const form = event.target;
    if (!form || form.tagName !== "FORM") return;
    const target = (form.getAttribute("target") || "").trim().toLowerCase();
    if (target === "" || target === "_self" || target === "_top" || target === "_parent") return;
    if ((form.getAttribute("method") || "get").trim().toLowerCase() !== "get") return;
    try {
      const url = new URL(form.getAttribute("action") || location.href, document.baseURI || location.href);
      const params = new URLSearchParams();
      for (const [key, value] of new FormData(form).entries()) {
        if (typeof value === "string") params.append(key, value);
      }
      const query = params.toString();
      if (query) url.search = query;
      if (openExternal(url.href)) {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
      }
    } catch (_) {}
  }, true);
})();"#;

const BACKGROUND_JS: &str = r#"const PORT = __PORT__;
const isHttpUrl = (value) => /^https?:\/\//i.test(value || "");
const openExternal = (url) => {
  if (!isHttpUrl(url)) return;
  fetch("http://127.0.0.1:" + PORT + "/open?url=" + encodeURIComponent(url), {
    mode: "no-cors",
  }).catch(() => {});
};

chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (message && message.type === "wgs-open-external" && typeof message.url === "string") {
    openExternal(message.url);
    sendResponse({ ok: true });
  }
});

const pendingTabs = new Set();
const externalizeTab = (tabId, url) => {
  if (typeof tabId !== "number" || !isHttpUrl(url)) return false;
  openExternal(url);
  chrome.tabs.remove(tabId).catch(() => {});
  return true;
};

chrome.tabs.onCreated.addListener((tab) => {
  if (typeof tab.id !== "number" || typeof tab.openerTabId !== "number") return;
  const url = tab.pendingUrl || tab.url || "";
  if (isHttpUrl(url)) {
    externalizeTab(tab.id, url);
  } else {
    pendingTabs.add(tab.id);
    setTimeout(() => pendingTabs.delete(tab.id), 15000);
  }
});

chrome.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {
  if (!pendingTabs.has(tabId)) return;
  const url = changeInfo.url || tab.url || tab.pendingUrl || "";
  if (isHttpUrl(url)) {
    pendingTabs.delete(tabId);
    externalizeTab(tabId, url);
  }
});

chrome.tabs.onRemoved.addListener((tabId) => {
  pendingTabs.delete(tabId);
});"#;

/// Build an extension that intercepts links and popups opened by a game and
/// forwards them to the launcher's local bridge, which opens them in the OS
/// default browser instead of another Chromium window.
pub fn prepare_extension(game_dir: &Path, bridge_port: u16) -> Result<PathBuf, String> {
    let dir = game_dir.join(EXTENSION_DIR_NAME);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create external links extension folder: {e}"))?;
    let manifest = serde_json::json!({
        "manifest_version": 3,
        "name": "WebGames Store External Links",
        "version": "1.0.0",
        "permissions": ["tabs"],
        "host_permissions": ["http://127.0.0.1/*"],
        "background": { "service_worker": "background.js" },
        "content_scripts": [
            {
                "matches": ["<all_urls>"],
                "js": ["bridge.js"],
                "run_at": "document_start",
                "all_frames": true
            },
            {
                "matches": ["<all_urls>"],
                "js": ["main.js"],
                "run_at": "document_start",
                "all_frames": true,
                "world": "MAIN"
            }
        ]
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(dir.join("manifest.json"), manifest_bytes)
        .map_err(|e| format!("Could not write external links extension manifest: {e}"))?;
    fs::write(dir.join("bridge.js"), BRIDGE_JS)
        .map_err(|e| format!("Could not write external links bridge script: {e}"))?;
    fs::write(dir.join("main.js"), MAIN_JS)
        .map_err(|e| format!("Could not write external links page script: {e}"))?;
    let background = BACKGROUND_JS.replace("__PORT__", &bridge_port.to_string());
    fs::write(dir.join("background.js"), background)
        .map_err(|e| format!("Could not write external links background script: {e}"))?;
    Ok(dir)
}
