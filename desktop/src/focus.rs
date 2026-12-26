#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use std::fs;
use std::path::{Path, PathBuf};

const CONTENT_JS: &str = include_str!("../resources/page-focus.js");
const EXTENSION_DIR_NAME: &str = "page-focus-ext";

fn match_pattern(url: &str) -> Result<String, String> {
    let parsed =
        reqwest::Url::parse(url).map_err(|e| format!("Invalid game URL for page focus: {e}"))?;
    let scheme = parsed.scheme();
    let host = parsed
        .host_str()
        .ok_or_else(|| "Game URL has no host for page focus.".to_string())?;
    if !matches!(scheme, "http" | "https") {
        return Err("Page focus only supports http/https URLs.".to_string());
    }
    Ok(format!("{scheme}://{host}/*"))
}

/// Write a tiny MV3 content-script extension for a game page whose own iframe
/// should be the whole window. It starts the page's game iframe and hides all
/// surrounding site chrome while keeping the page top-level, so the site's own
/// COOP/COEP headers provide cross-origin isolation.
pub fn prepare_extension(game_dir: &Path, url: &str) -> Result<PathBuf, String> {
    let pattern = match_pattern(url)?;
    let ext_dir = game_dir.join(EXTENSION_DIR_NAME);
    fs::create_dir_all(&ext_dir)
        .map_err(|e| format!("Could not create page focus extension folder: {e}"))?;

    let manifest = serde_json::json!({
        "manifest_version": 3,
        "name": "WebGames Store Page Focus",
        "version": "1.0",
        "content_scripts": [
            {
                "matches": [pattern],
                "js": ["content.js"],
                "run_at": "document_start"
            }
        ]
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(ext_dir.join("manifest.json"), manifest_bytes)
        .map_err(|e| format!("Could not write page focus manifest: {e}"))?;
    fs::write(ext_dir.join("content.js"), CONTENT_JS)
        .map_err(|e| format!("Could not write page focus script: {e}"))?;
    Ok(ext_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util;

    #[test]
    fn prepares_extension_matching_only_the_game_page() {
        let temp = std::env::temp_dir().join(format!(
            "wgs-page-focus-test-{}-{}",
            std::process::id(),
            util::now_unix()
        ));
        let ext_dir =
            prepare_extension(&temp, "https://wasmarcade.com/gta-5?mode=sandbox").unwrap();
        let manifest: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(ext_dir.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["manifest_version"], 3);
        assert_eq!(
            manifest["content_scripts"][0]["matches"],
            serde_json::json!(["https://wasmarcade.com/*"])
        );
        assert_eq!(manifest["content_scripts"][0]["js"][0], "content.js");
        assert_eq!(manifest["content_scripts"][0]["run_at"], "document_start");
        assert_eq!(
            fs::read_to_string(ext_dir.join("content.js")).unwrap(),
            CONTENT_JS
        );
        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn rejects_non_http_urls() {
        let temp = std::env::temp_dir().join(format!(
            "wgs-page-focus-test-bad-{}-{}",
            std::process::id(),
            util::now_unix()
        ));
        assert!(prepare_extension(&temp, "ftp://example.com/game").is_err());
    }
}
