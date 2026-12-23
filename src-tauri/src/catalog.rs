use crate::util;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::Duration;

pub const DEFAULT_CATALOG_URL: &str =
    "https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog.json";

pub fn catalog_url() -> String {
    std::env::var("WEBGAMES_CATALOG_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CATALOG_URL.to_string())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub url: String,
    pub icon: String,
    pub preview: String,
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
    pub url: String,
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
        if !(game.icon.starts_with("https://") || game.icon.starts_with("http://")) {
            return Err(format!("Game '{}' has an invalid icon URL", game.id));
        }
        if !(game.preview.starts_with("https://") || game.preview.starts_with("http://")) {
            return Err(format!("Game '{}' has an invalid preview URL", game.id));
        }
        if game.icon.trim().is_empty() || game.preview.trim().is_empty() {
            return Err(format!(
                "Game '{}' must provide both icon and preview URLs",
                game.id
            ));
        }
    }
    Ok(())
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
        url: catalog_url(),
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
