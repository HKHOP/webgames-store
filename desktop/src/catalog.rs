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
    /// Chrome extensions that belong only to this game. They are downloaded
    /// (with SHA-256 verification when pinned) into the game's own
    /// `extensions/<id>/` folder during install/repair and loaded only for
    /// this game's profile — never shared with other games and never
    /// downloaded at launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<GameExtension>,
    /// When true, the game downloads its assets behind a loading screen on
    /// first load (Unity-style loaders). After install, the store runs the
    /// game once in headless Chromium so those assets land in the game's
    /// profile cache in the background; see `asset_prefetch`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub prefetch_assets: bool,
}

/// A per-game Chrome extension archive (`.zip` or `.crx`) referenced from the
/// catalog. `url` must be HTTPS; `sha256` and `version` are optional but
/// recommended — when the catalog changes them, the next install/repair or
/// runtime-update check re-downloads the extension for that game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameExtension {
    /// Filesystem-safe slug (lowercase letters, digits, `-`, `_`). Unique
    /// within the game; used as the folder name under `extensions/`.
    pub id: String,
    /// Display name shown in Downloads and the game page details.
    #[serde(default)]
    pub name: String,
    /// HTTPS URL of the `.zip`/`.crx` extension archive.
    pub url: String,
    /// Expected SHA-256 (64 hex chars) of the archive, when pinned.
    #[serde(default)]
    pub sha256: String,
    /// Extension version label recorded in the installed marker.
    #[serde(default)]
    pub version: String,
}

impl GameExtension {
    pub fn title(&self) -> &str {
        let name = self.name.trim();
        if name.is_empty() {
            &self.id
        } else {
            name
        }
    }
}

pub fn valid_extension_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn valid_extension_archive_url(url: &str) -> bool {
    let url = url.trim();
    if !url.starts_with("https://") {
        return false;
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.ends_with(".zip") || path.ends_with(".crx")
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn default_block_ads() -> bool {
    true
}

fn is_false(value: &bool) -> bool {
    !*value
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
        let mut extension_ids = HashSet::new();
        for extension in &game.extensions {
            if !valid_extension_id(&extension.id) {
                return Err(format!(
                    "Game '{}' has an invalid extension id '{}'",
                    game.id, extension.id
                ));
            }
            if !extension_ids.insert(extension.id.clone()) {
                return Err(format!(
                    "Game '{}' has a duplicate extension id '{}'",
                    game.id, extension.id
                ));
            }
            if !valid_extension_archive_url(&extension.url) {
                return Err(format!(
                    "Game '{}' extension '{}' must link to an https .zip or .crx archive",
                    game.id, extension.id
                ));
            }
            let sha256 = extension.sha256.trim();
            if !sha256.is_empty() && !valid_sha256(sha256) {
                return Err(format!(
                    "Game '{}' extension '{}' has an invalid sha256",
                    game.id, extension.id
                ));
            }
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

/// Apply whatever link metadata is already in the local cache — no network.
/// This is the fast path used when a catalog load returns: the JSON is in
/// hand immediately, and fetching fresh metadata for every game page is
/// deferred to background enrichment / on-demand detail loads.
pub fn apply_cached_metadata(games: &mut [GameEntry]) {
    let cache = linkmeta::load_cache();
    if cache.is_empty() {
        return;
    }
    for game in games.iter_mut() {
        if let Some(cached) = cache.get(&game.url) {
            let meta = cached.metadata();
            apply_link_metadata(game, &meta);
        }
    }
}

fn cached_entry_fresh(entry: &CachedLink, force_refresh: bool, now: u64) -> bool {
    !force_refresh && entry.manifest_checked && linkmeta::is_fresh(entry, now)
}

/// Whether any game's cached link metadata is missing or past its TTL, i.e.
/// whether a background enrichment pass would actually fetch anything.
pub fn metadata_stale(games: &[GameEntry]) -> bool {
    let cache = linkmeta::load_cache();
    let now = util::now_unix();
    games.iter().any(|game| {
        cache
            .get(&game.url)
            .map(|entry| !cached_entry_fresh(entry, false, now))
            .unwrap_or(true)
    })
}

fn merge_cached_link(
    previous: Option<&CachedLink>,
    meta: &LinkMetadata,
    now: u64,
) -> CachedLink {
    let keep = |new: String, old: Option<String>| -> String {
        if new.trim().is_empty() {
            old.unwrap_or_default()
        } else {
            new
        }
    };
    CachedLink {
        fetched_at: now,
        title: keep(meta.title.clone(), previous.map(|p| p.title.clone())),
        description: keep(
            meta.description.clone(),
            previous.map(|p| p.description.clone()),
        ),
        image: keep(meta.image.clone(), previous.map(|p| p.image.clone())),
        favicon: keep(meta.favicon.clone(), previous.map(|p| p.favicon.clone())),
        pwa_icon: keep(meta.pwa_icon.clone(), previous.map(|p| p.pwa_icon.clone())),
        manifest_checked: true,
    }
}

/// Fill in missing artwork and descriptions from each game page's link preview
/// (Open Graph / Twitter Card tags). Catalog `icon` and `preview` values are
/// manual overrides and always win over fetched metadata. This fetches game
/// pages over the network, so callers must not put it on the catalog-load
/// critical path — run it in the background or on demand for one game.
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
            .map(|entry| cached_entry_fresh(entry, force_refresh, now))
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
                let entry = merge_cached_link(cache.get(&url), &meta, now);
                cache.insert(url, entry);
            }
        }
        let _ = linkmeta::save_cache(&cache);
    }

    apply_cached_metadata(&mut games);
    games
}

/// Enrich a single game on demand (e.g. when its detail page is opened):
/// serves the cached entry while fresh, otherwise fetches just that page.
pub async fn enrich_one(client: &reqwest::Client, mut game: GameEntry) -> GameEntry {
    let mut cache = linkmeta::load_cache();
    let now = util::now_unix();
    let fresh = cache
        .get(&game.url)
        .map(|entry| cached_entry_fresh(entry, false, now))
        .unwrap_or(false);
    if !fresh {
        if let Ok(meta) = linkmeta::fetch(client, &game.url).await {
            if !(meta.is_empty() && !cache.contains_key(&game.url)) {
                let entry = merge_cached_link(cache.get(&game.url), &meta, now);
                cache.insert(game.url.clone(), entry);
                let _ = linkmeta::save_cache(&cache);
            }
        }
    }
    if let Some(cached) = cache.get(&game.url) {
        let meta = cached.metadata();
        apply_link_metadata(&mut game, &meta);
    }
    game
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
    let mut games = cache.catalog.games;
    // Stored entries were saved enriched, but re-applying the (possibly
    // newer) link cache keeps on-demand/background enrichment visible here.
    apply_cached_metadata(&mut games);
    Ok(CatalogResponse {
        games,
        sources: catalog_urls(),
        offline,
        fetched_at: cache.fetched_at,
    })
}

/// Replace one entry in the cached catalog (used after on-demand enrichment
/// of a single game) and persist it with the cache's original fetched_at.
pub async fn update_cached_game(entry: &GameEntry) -> Result<(), String> {
    let Some(mut cache) = load_cache()? else {
        return Err("No cached catalog is available yet.".to_string());
    };
    let Some(existing) = cache
        .catalog
        .games
        .iter_mut()
        .find(|game| game.id == entry.id)
    else {
        return Err(format!("Game '{}' is not in the cached catalog.", entry.id));
    };
    *existing = entry.clone();
    save_cache(&cache.catalog, cache.fetched_at).await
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
            extensions: Vec::new(),
            prefetch_assets: false,
        }
    }

    #[test]
    fn merge_cached_link_keeps_previous_fields_when_new_ones_are_empty() {
        let previous = CachedLink {
            fetched_at: 1,
            title: "Old title".to_string(),
            description: "Old description".to_string(),
            image: "https://example.com/old.jpg".to_string(),
            favicon: "https://example.com/old.ico".to_string(),
            pwa_icon: "https://example.com/old.png".to_string(),
            manifest_checked: false,
        };
        let meta = LinkMetadata {
            title: String::new(),
            description: "New description".to_string(),
            image: String::new(),
            favicon: "https://example.com/new.ico".to_string(),
            manifest: String::new(),
            pwa_icon: String::new(),
        };
        let merged = merge_cached_link(Some(&previous), &meta, 99);
        assert_eq!(merged.fetched_at, 99);
        assert!(merged.manifest_checked);
        assert_eq!(merged.title, "Old title");
        assert_eq!(merged.description, "New description");
        assert_eq!(merged.image, "https://example.com/old.jpg");
        assert_eq!(merged.favicon, "https://example.com/new.ico");
        assert_eq!(merged.pwa_icon, "https://example.com/old.png");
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
            extensions: Vec::new(),
            prefetch_assets: false,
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
            authors: Vec::new(),
            preview: "https://example.com/preview.png".to_string(),
            block_ads: false,
            embed: true,
            embed_sandbox: "allow-scripts allow-same-origin".to_string(),
            embed_allow: "cross-origin-isolated; fullscreen".to_string(),
            embed_referrer_policy: "no-referrer".to_string(),
            embed_ignore_x_frame: true,
            focus_iframe: true,
            extensions: Vec::new(),
            prefetch_assets: false,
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
            extensions: Vec::new(),
            prefetch_assets: false,
        };
        assert!(validate_catalog(&catalog_with(entry.clone())).is_err());
        entry.icon = String::new();
        entry.app_icon = "ftp://example.com/favicon.png".to_string();
        assert!(validate_catalog(&catalog_with(entry.clone())).is_err());
        entry.app_icon = String::new();
        entry.preview = "ftp://example.com/preview.png".to_string();
        assert!(validate_catalog(&catalog_with(entry)).is_err());
    }

    #[test]
    fn validation_accepts_and_rejects_per_game_extensions() {
        let mut entry = game_with("", "");
        let extension = GameExtension {
            id: "hide-site-ui".to_string(),
            name: "Hide Site UI".to_string(),
            url: "https://raw.githubusercontent.com/HKHOP/webgames-store/main/extensions/per-game/hide.zip".to_string(),
            sha256: "a".repeat(64),
            version: "1".to_string(),
        };
        entry.extensions = vec![extension.clone()];
        assert!(validate_catalog(&catalog_with(entry.clone())).is_ok());

        let mut bad = extension.clone();
        bad.id = "Hide UI".to_string();
        entry.extensions = vec![bad];
        assert!(validate_catalog(&catalog_with(entry.clone())).is_err());

        let mut bad = extension.clone();
        bad.url = "http://example.com/hide.zip".to_string();
        entry.extensions = vec![bad];
        assert!(validate_catalog(&catalog_with(entry.clone())).is_err());

        let mut bad = extension.clone();
        bad.url = "https://example.com/hide.tar".to_string();
        entry.extensions = vec![bad];
        assert!(validate_catalog(&catalog_with(entry.clone())).is_err());

        let mut bad = extension.clone();
        bad.sha256 = "not-a-sha".to_string();
        entry.extensions = vec![bad];
        assert!(validate_catalog(&catalog_with(entry.clone())).is_err());

        entry.extensions = vec![extension.clone(), extension.clone()];
        assert!(validate_catalog(&catalog_with(entry)).is_err());
    }
}
