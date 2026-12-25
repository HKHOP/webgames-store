use crate::linkmeta::{self, CachedLink, LinkMetadata};
use crate::util;
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::Duration;

pub const DEFAULT_CATALOG_URL: &str =
    "https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog.json";

fn valid_source(url: &str) -> bool {
    let url = url.trim();
    url.starts_with("https://") || url.starts_with("http://")
}

/// Catalog links configured by the user, or the public catalog by default.
/// `WEBGAMES_CATALOG_URL` overrides the list (useful for development).
pub fn catalog_urls() -> Vec<String> {
    if let Ok(env) = std::env::var("WEBGAMES_CATALOG_URL") {
        let env = env.trim();
        if !env.is_empty() {
            return vec![env.to_string()];
        }
    }
    let Ok(path) = util::catalog_sources_path() else {
        return vec![DEFAULT_CATALOG_URL.to_string()];
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return vec![DEFAULT_CATALOG_URL.to_string()];
    };
    let sources: Vec<String> = match serde_json::from_str(&text) {
        Ok(sources) => sources,
        Err(_) => return vec![DEFAULT_CATALOG_URL.to_string()],
    };
    sources
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| valid_source(s))
        .collect()
}

fn normalize_sources(sources: &[String]) -> Result<Vec<String>, String> {
    let mut normalized: Vec<String> = Vec::new();
    for source in sources {
        let source = source.trim();
        if source.is_empty() {
            continue;
        }
        if !valid_source(source) {
            return Err(format!(
                "Catalog link must start with http:// or https://: {source}"
            ));
        }
        if !normalized.iter().any(|s| s == source) {
            normalized.push(source.to_string());
        }
    }
    Ok(normalized)
}

/// Persist the catalog link list. Returns the normalized list.
pub fn save_catalog_urls(sources: &[String]) -> Result<Vec<String>, String> {
    let normalized = normalize_sources(sources)?;
    let path = util::catalog_sources_path()?;
    let data = serde_json::to_vec_pretty(&normalized).map_err(|e| e.to_string())?;
    std::fs::write(&path, data).map_err(|e| format!("Could not save catalog links: {e}"))?;
    Ok(normalized)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Actual creator(s)/developer(s) shown as "Made by" on the game page.
    #[serde(default)]
    pub authors: Vec<String>,
    pub url: String,
    #[serde(default)]
    pub icon: String,
    /// PWA icon discovered on the game page (or a favicon fallback), used for
    /// launcher and window icons. `alias` keeps older saved game metadata
    /// readable.
    #[serde(default, alias = "favicon")]
    pub app_icon: String,
    #[serde(default)]
    pub preview: String,
    /// Load the bundled MV3 ad blocker for this game. Defaults to enabled so
    /// older catalog entries also get ad blocking once the extension is present.
    #[serde(default = "default_block_ads")]
    pub block_ads: bool,
    /// When true, launch the game inside a local full-viewport iframe wrapper
    /// served over `127.0.0.1` with COOP/COEP headers so `cross-origin-isolated`
    /// iframes work without navigating to the framed URL directly.
    #[serde(default)]
    pub embed: bool,
    #[serde(default)]
    pub embed_sandbox: String,
    #[serde(default)]
    pub embed_allow: String,
    #[serde(default)]
    pub embed_referrer_policy: String,
    /// When true (and `embed` is true), load the Chrome Web Store
    /// "Ignore X-Frame-Options" extension in the game profile, with static
    /// rules that strip framing headers and set COOP/COEP-compatible headers
    /// on `sub_frame` responses.
    #[serde(default)]
    pub embed_ignore_x_frame: bool,
    /// When true, navigate to the game page directly and load a small content
    /// script that starts and maximizes the page's own game iframe, hiding the
    /// rest of the site chrome.
    #[serde(default)]
    pub focus_iframe: bool,
}

fn default_block_ads() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Catalog {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub games: Vec<GameEntry>,
}

fn default_schema_version() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize)]
pub struct CatalogResponse {
    pub games: Vec<GameEntry>,
    pub sources: Vec<String>,
    pub offline: bool,
    pub fetched_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedCatalog {
    fetched_at: u64,
    catalog: Catalog,
}

fn validate_catalog(catalog: &Catalog) -> Result<(), String> {
    let mut seen = HashSet::new();
    for game in &catalog.games {
        if game.id.trim().is_empty() {
            return Err("Catalog contains a game with an empty id".to_string());
        }
        if !seen.insert(game.id.clone()) {
            return Err(format!("Duplicate game id in catalog: {}", game.id));
        }
        if game.name.trim().is_empty() {
            return Err(format!("Game '{}' has an empty name", game.id));
        }
        if !(game.url.starts_with("https://") || game.url.starts_with("http://")) {
            return Err(format!("Game '{}' has an invalid url", game.id));
        }
        let icon = game.icon.trim();
        if !icon.is_empty() && !(icon.starts_with("https://") || icon.starts_with("http://")) {
            return Err(format!("Game '{}' has an invalid icon URL", game.id));
        }
        let app_icon = game.app_icon.trim();
        if !app_icon.is_empty()
            && !(app_icon.starts_with("https://") || app_icon.starts_with("http://"))
        {
            return Err(format!("Game '{}' has an invalid app icon URL", game.id));
        }
        let preview = game.preview.trim();
        if !preview.is_empty()
            && !(preview.starts_with("https://") || preview.starts_with("http://"))
        {
            return Err(format!("Game '{}' has an invalid preview URL", game.id));
        }
    }
    Ok(())
}

fn apply_link_metadata(game: &mut GameEntry, meta: &LinkMetadata) {
    // Catalog artwork is a manual override and always wins; fetched preview
    // metadata only fills in games that do not specify an image.
    if game.preview.trim().is_empty() {
        let fetched_image = meta.image.trim();
        if !fetched_image.is_empty() {
            game.preview = fetched_image.to_string();
        }
    }
    // Prefer the PWA/manifest icon, then the page favicon (which falls back
    // to the site's conventional `/favicon.ico`).
    let pwa_icon = meta.pwa_icon.trim();
    let favicon = meta.favicon.trim();
    let catalog_icon = game.icon.trim();
    let chosen_icon = if !catalog_icon.is_empty() {
        catalog_icon
    } else if !pwa_icon.is_empty() {
        pwa_icon
    } else {
        favicon
    };
    if !chosen_icon.is_empty() {
        game.app_icon = chosen_icon.to_string();
    }
    let fetched_description = meta.description.trim();
    if !fetched_description.is_empty() {
        game.description = fetched_description.to_string();
    }
}

/// Fill in missing artwork and descriptions from each game page's link preview
/// (Open Graph / Twitter Card tags). Catalog `icon` and `preview` values are
/// manual overrides and always win over fetched metadata.
pub async fn enrich_games(
    client: &reqwest::Client,
    mut games: Vec<GameEntry>,
    force_refresh: bool,
) -> Vec<GameEntry> {
    let now = util::now_unix();
    let mut cache = linkmeta::load_cache();

    let mut pending: Vec<(usize, String)> = Vec::new();
    for (index, game) in games.iter().enumerate() {
        let fresh = cache
            .get(&game.url)
            .map(|entry| !force_refresh && entry.manifest_checked && linkmeta::is_fresh(entry, now))
            .unwrap_or(false);
        if !fresh {
            pending.push((index, game.url.clone()));
        }
    }

    if !pending.is_empty() {
        let results: Vec<(String, Result<linkmeta::LinkMetadata, String>)> = stream::iter(pending)
            .map(|(_index, url)| {
                let client = client.clone();
                async move {
                    let result = linkmeta::fetch(&client, &url).await;
                    (url, result)
                }
            })
            .buffer_unordered(6)
            .collect()
            .await;

        for (url, result) in results {
            if let Ok(meta) = result {
                if meta.is_empty() && !cache.contains_key(&url) {
                    continue;
                }
                let previous = cache.get(&url).cloned();
                let keep = |new: String, old: Option<String>| -> String {
                    if new.trim().is_empty() {
                        old.unwrap_or_default()
                    } else {
                        new
                    }
                };
                let entry = CachedLink {
                    fetched_at: now,
                    title: keep(meta.title, previous.as_ref().map(|p| p.title.clone())),
                    description: keep(
                        meta.description,
                        previous.as_ref().map(|p| p.description.clone()),
                    ),
                    image: keep(meta.image, previous.as_ref().map(|p| p.image.clone())),
                    favicon: keep(meta.favicon, previous.as_ref().map(|p| p.favicon.clone())),
                    pwa_icon: keep(meta.pwa_icon, previous.as_ref().map(|p| p.pwa_icon.clone())),
                    manifest_checked: true,
                };
                cache.insert(url, entry);
            }
        }
        let _ = linkmeta::save_cache(&cache);
    }

    for game in &mut games {
        let Some(cached) = cache.get(&game.url) else {
            continue;
        };
        let meta = cached.metadata();
        apply_link_metadata(game, &meta);
    }
    games
}

pub async fn fetch_remote(client: &reqwest::Client, url: &str) -> Result<Catalog, String> {
    let response = client
        .get(url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Could not reach the catalog: {e}"))?;
    let response = response
        .error_for_status()
        .map_err(|e| format!("Catalog server returned an error: {e}"))?;
    let catalog: Catalog = response
        .json()
        .await
        .map_err(|e| format!("Catalog JSON is invalid: {e}"))?;
    validate_catalog(&catalog)?;
    Ok(catalog)
}

pub async fn save_cache(catalog: &Catalog, fetched_at: u64) -> Result<(), String> {
    let cache = CachedCatalog {
        fetched_at,
        catalog: catalog.clone(),
    };
    let path = util::catalog_cache_path()?;
    let data = serde_json::to_vec_pretty(&cache).map_err(|e| e.to_string())?;
    tokio::fs::write(&path, data)
        .await
        .map_err(|e| format!("Could not cache catalog: {e}"))
}

fn load_cache() -> Result<Option<CachedCatalog>, String> {
    let path = util::catalog_cache_path()?;
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("Could not read cached catalog: {e}"))?;
    match serde_json::from_str::<CachedCatalog>(&text) {
        Ok(cache) => {
            if validate_catalog(&cache.catalog).is_ok() {
                Ok(Some(cache))
            } else {
                Ok(None)
            }
        }
        Err(_) => Ok(None),
    }
}

pub fn cached_response(offline: bool) -> Result<CatalogResponse, String> {
    let Some(cache) = load_cache()? else {
        return Err("No cached catalog is available yet.".to_string());
    };
    Ok(CatalogResponse {
        games: cache.catalog.games,
        sources: catalog_urls(),
        offline,
        fetched_at: cache.fetched_at,
    })
}

pub fn find_cached_game(id: &str) -> Result<Option<GameEntry>, String> {
    let Some(cache) = load_cache()? else {
        return Ok(None);
    };
    Ok(cache.catalog.games.into_iter().find(|g| g.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata_with(image: &str) -> LinkMetadata {
        LinkMetadata {
            title: "Demo".to_string(),
            description: "Fetched description".to_string(),
            image: image.to_string(),
            favicon: "https://example.com/favicon.ico".to_string(),
            manifest: String::new(),
            pwa_icon: "https://example.com/pwa.png".to_string(),
        }
    }

    fn game_with(icon: &str, preview: &str) -> GameEntry {
        GameEntry {
            id: "demo".to_string(),
            name: "Demo".to_string(),
            description: String::new(),
            authors: Vec::new(),
            url: "https://example.com/play".to_string(),
            icon: icon.to_string(),
            app_icon: String::new(),
            preview: preview.to_string(),
            block_ads: true,
            embed: false,
            embed_sandbox: String::new(),
            embed_allow: String::new(),
            embed_referrer_policy: String::new(),
            embed_ignore_x_frame: false,
            focus_iframe: false,
        }
    }

    #[test]
    fn catalog_artwork_overrides_fetched_link_metadata() {
        let mut game = game_with(
            "https://example.com/manual-icon.png",
            "https://example.com/manual-preview.jpg",
        );
        apply_link_metadata(
            &mut game,
            &metadata_with("https://example.com/og-image.jpg"),
        );
        assert_eq!(game.app_icon, "https://example.com/manual-icon.png");
        assert_eq!(game.preview, "https://example.com/manual-preview.jpg");
    }

    #[test]
    fn fetched_metadata_fills_missing_catalog_artwork() {
        let mut game = game_with("", "");
        apply_link_metadata(
            &mut game,
            &metadata_with("https://example.com/og-image.jpg"),
        );
        assert_eq!(game.app_icon, "https://example.com/pwa.png");
        assert_eq!(game.preview, "https://example.com/og-image.jpg");
    }

    fn catalog_with(entry: GameEntry) -> Catalog {
        Catalog {
            schema_version: 1,
            games: vec![entry],
        }
    }

    #[test]
    fn validation_allows_games_without_catalog_artwork_or_description() {
        let entry = GameEntry {
            id: "demo".to_string(),
            name: "Demo".to_string(),
            description: String::new(),
            authors: Vec::new(),
            url: "https://example.com/play".to_string(),
            icon: String::new(),
            app_icon: String::new(),
            preview: String::new(),
            block_ads: true,
            embed: false,
            embed_sandbox: String::new(),
            embed_allow: String::new(),
            embed_referrer_policy: String::new(),
            embed_ignore_x_frame: false,
            focus_iframe: false,
        };
        assert!(validate_catalog(&catalog_with(entry)).is_ok());
    }

    #[test]
    fn validation_accepts_optional_fallback_urls() {
        let entry = GameEntry {
            id: "demo".to_string(),
            name: "Demo".to_string(),
            description: "Fallback description".to_string(),
            url: "https://example.com/play".to_string(),
            icon: "https://example.com/icon.png".to_string(),
            app_icon: "https://example.com/favicon.png".to_string(),
            preview: "https://example.com/preview.png".to_string(),
            block_ads: false,
            embed: true,
            embed_sandbox: "allow-scripts allow-same-origin".to_string(),
            embed_allow: "cross-origin-isolated; fullscreen".to_string(),
            embed_referrer_policy: "no-referrer".to_string(),
            embed_ignore_x_frame: true,
            focus_iframe: true,
        };
        assert!(validate_catalog(&catalog_with(entry)).is_ok());
    }

    #[test]
    fn catalog_sources_are_trimmed_deduplicated_and_validated() {
        let normalized = normalize_sources(&[
            " https://example.com/catalog.json ".to_string(),
            "https://example.com/catalog.json".to_string(),
            String::new(),
            "https://other.example/catalog.json".to_string(),
        ])
        .unwrap();
        assert_eq!(
            normalized,
            vec![
                "https://example.com/catalog.json",
                "https://other.example/catalog.json"
            ]
        );
        assert!(normalize_sources(&["ftp://example.com/catalog.json".to_string()]).is_err());
    }

    #[test]
    fn validation_rejects_invalid_optional_urls() {
        let mut entry = GameEntry {
            id: "demo".to_string(),
            name: "Demo".to_string(),
            description: String::new(),
            authors: Vec::new(),
            url: "https://example.com/play".to_string(),
            icon: "not-a-url".to_string(),
            app_icon: String::new(),
            preview: String::new(),
            block_ads: true,
            embed: false,
            embed_sandbox: String::new(),
            embed_allow: String::new(),
            embed_referrer_policy: String::new(),
            embed_ignore_x_frame: false,
            focus_iframe: false,
        };
        assert!(validate_catalog(&catalog_with(entry.clone())).is_err());
        entry.icon = String::new();
        entry.app_icon = "ftp://example.com/favicon.png".to_string();
        assert!(validate_catalog(&catalog_with(entry.clone())).is_err());
        entry.app_icon = String::new();
        entry.preview = "ftp://example.com/preview.png".to_string();
        assert!(validate_catalog(&catalog_with(entry)).is_err());
    }
}
