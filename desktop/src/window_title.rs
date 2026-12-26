#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use std::path::{Path, PathBuf};

/// Build an extension that pins the app window title to the catalog game name.
pub fn prepare_extension(
    game_dir: &Path,
    title: &str,
    reporter_port: u16,
    icon_path: Option<&Path>,
) -> Result<PathBuf, String> {
    let dir = game_dir.join("window-title-ext");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create game title extension folder: {e}"))?;
    let title = serde_json::to_string(title)
        .map_err(|e| format!("Could not encode game title: {e}"))?;
    let manifest = r#"{"manifest_version":3,"name":"WebGames Store Window Title","version":"1.0.0","host_permissions":["http://127.0.0.1/*"],"content_scripts":[{"matches":["<all_urls>"],"js":["title.js"],"run_at":"document_start","all_frames":false}] }"#;
    std::fs::write(dir.join("manifest.json"), manifest)
        .map_err(|e| format!("Could not write game title extension manifest: {e}"))?;
    let mut script = format!(r#"(() => {{ const fixed = {title}; const report = value => {{ if (!value || value === fixed) return; fetch('http://127.0.0.1:{reporter_port}/?title=' + encodeURIComponent(value), {{ mode: 'no-cors' }}).catch(() => {{}}); }}; const pin = () => {{ const current = document.title.trim(); if (current && current !== fixed) report(current); if (document.title !== fixed) document.title = fixed; }}; pin(); new MutationObserver(pin).observe(document, {{ childList: true, subtree: true, characterData: true }}); }})();"#);
    if let Some(icon_path) = icon_path {
        if let Ok(icon) = image::open(icon_path) {
            icon.save_with_format(dir.join("icon.png"), image::ImageFormat::Png)
                .map_err(|e| format!("Could not prepare game window icon: {e}"))?;
            let manifest = r#"{"manifest_version":3,"name":"WebGames Store Window Title","version":"1.0.0","icons":{"128":"icon.png"},"web_accessible_resources":[{"resources":["icon.png"],"matches":["<all_urls>"]}],"host_permissions":["http://127.0.0.1/*"],"content_scripts":[{"matches":["<all_urls>"],"js":["title.js"],"run_at":"document_start","all_frames":false}]}"#;
            std::fs::write(dir.join("manifest.json"), manifest)
                .map_err(|e| format!("Could not update game title extension manifest: {e}"))?;
            script = script.replace(
                "new MutationObserver(pin).observe(document, { childList: true, subtree: true, characterData: true });",
                "const setIcon = () => { let link = document.querySelector('link[data-wgs-icon]'); if (!link) { link = document.createElement('link'); link.rel = 'icon'; link.dataset.wgsIcon = 'true'; link.href = chrome.runtime.getURL('icon.png'); } const parent = document.head || document.documentElement; if (parent && link.parentElement !== parent) parent.appendChild(link); }; setIcon(); new MutationObserver(() => { pin(); setIcon(); }).observe(document, { childList: true, subtree: true, characterData: true });",
            );
        }
    }
    std::fs::write(dir.join("title.js"), script)
        .map_err(|e| format!("Could not write game title extension script: {e}"))?;
    Ok(dir)
}
