use crate::catalog::{self, Catalog, CatalogResponse, GameEntry};
use crate::games::{self, InstalledGame};
use crate::launcher;
use crate::runtime::{self, RuntimeSource};
use crate::shortcuts;
use crate::updater;
use crate::util::{self, ProgressEvent};
use crate::AppState;
use futures_util::stream::{self, StreamExt};
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, State};

#[derive(Serialize, Clone)]
pub struct RuntimeCacheView {
    pub version: String,
    pub size_bytes: u64,
    pub in_use_by: Vec<String>,
    pub executable: String,
}

/// One extension whose downloaded copy differs from the latest build:
/// a shared store extension (uBlock Origin Lite, Ignore X-Frame-Options —
/// resolved through the hosted `versions.json`) or a per-game extension
/// declared in the catalog. `game_id`/`game_name` are only set for per-game
/// extensions.
#[derive(Serialize, Clone)]
pub struct ExtensionUpdateView {
    pub slug: String,
    pub title: String,
    pub game_id: Option<String>,
    pub game_name: Option<String>,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct RuntimeStatus {
    pub latest_version: Option<String>,
    pub cached_versions: Vec<RuntimeCacheView>,
    pub update_available: bool,
    pub extension_update_available: bool,
    pub extension_updates: Vec<ExtensionUpdateView>,
    pub offline: bool,
    pub error: Option<String>,
    pub data_dir: String,
    pub platform: String,
}

fn emit_error_progress(
    app: &AppHandle,
    kind: &str,
    game_id: Option<&str>,
    version: Option<&str>,
    message: &str,
) {
    runtime::emit_progress(
        app,
        ProgressEvent {
            kind: kind.to_string(),
            game_id: game_id.map(str::to_string),
            version: version.map(str::to_string),
            stage: "error".to_string(),
            downloaded: 0,
            total: None,
            message: Some(message.to_string()),
        },
    );
}

/// Download/update the shared extensions a game (or the installed library)
/// needs, alongside the Chromium runtime. Failures are reported as tracked
/// extension downloads and, for a specific game, as an install warning —
/// they never fail the install itself.
async fn prefetch_extensions(
    app: &AppHandle,
    client: &reqwest::Client,
    needs_adblock: bool,
    needs_xframe: bool,
    game_id: Option<&str>,
) {
    if needs_adblock {
        if let Err(err) = crate::adblock::ensure_downloaded(Some(app), client, game_id).await {
            if let Some(id) = game_id {
                runtime::emit_progress(
                    app,
                    ProgressEvent {
                        kind: "install".to_string(),
                        game_id: Some(id.to_string()),
                        version: None,
                        stage: "warning".to_string(),
                        downloaded: 0,
                        total: None,
                        message: Some(format!("uBlock Origin Lite could not be downloaded: {err}")),
                    },
                );
            }
        }
    }
    if needs_xframe {
        if let Err(err) = crate::xframe::ensure_downloaded(Some(app), client, game_id).await {
            if let Some(id) = game_id {
                runtime::emit_progress(
                    app,
                    ProgressEvent {
                        kind: "install".to_string(),
                        game_id: Some(id.to_string()),
                        version: None,
                        stage: "warning".to_string(),
                        downloaded: 0,
                        total: None,
                        message: Some(format!(
                            "The X-Frame-Options extension could not be downloaded: {err}"
                        )),
                    },
                );
            }
        }
    }
}

/// Download the per-game extensions a catalog entry declares into that
/// game's own folder. Failures surface as install warnings (like the shared
/// extensions) and never fail the install itself; launch only uses what is
/// already downloaded.
async fn prefetch_game_extensions(
    app: &AppHandle,
    client: &reqwest::Client,
    entry: &GameEntry,
    dir: &std::path::Path,
    game_id: &str,
) {
    // Drop copies of extensions the catalog no longer lists for this game.
    crate::game_extension::prune_removed(dir, &entry.extensions);
    for extension in &entry.extensions {
        if let Err(err) = crate::game_extension::ensure_downloaded(
            Some(app),
            client,
            dir,
            extension,
            Some(game_id),
        )
        .await
        {
            runtime::emit_progress(
                app,
                ProgressEvent {
                    kind: "install".to_string(),
                    game_id: Some(game_id.to_string()),
                    version: None,
                    stage: "warning".to_string(),
                    downloaded: 0,
                    total: None,
                    message: Some(format!(
                        "The {} extension could not be downloaded: {err}",
                        extension.title()
                    )),
                },
            );
        }
    }
}

async fn build_status(
    client: &reqwest::Client,
    latest_result: Option<Result<RuntimeSource, String>>,
) -> RuntimeStatus {
    let latest = match latest_result {
        Some(result) => result,
        None => runtime::fetch_latest(client).await,
    };
    let (latest_version, offline, error) = match latest {
        Ok(source) => (Some(source.version), false, None),
        Err(err) => (None, true, Some(err)),
    };
    let installed = games::installed_games().unwrap_or_default();
    let cached = runtime::cached_versions().unwrap_or_default();
    let mut cached_versions = Vec::new();
    for version in cached {
        let dir = runtime::cached_version_dir(&version).unwrap_or_default();
        let size_bytes = if dir.as_os_str().is_empty() {
            0
        } else {
            util::dir_size(&dir)
        };
        let in_use_by = installed
            .iter()
            .filter(|g| g.runtime_version == version)
            .map(|g| g.entry.name.clone())
            .collect();
        cached_versions.push(RuntimeCacheView {
            version,
            size_bytes,
            in_use_by,
            executable: runtime::exe_relative().unwrap_or_default(),
        });
    }
    let mut update_available = false;
    if let Some(ref latest_ver) = latest_version {
        for game in &installed {
            let exe_missing = match games::game_dir(game) {
                Ok(dir) => !launcher::runtime_exe_in(&dir).is_file(),
                Err(_) => true,
            };
            if exe_missing || runtime::is_newer(latest_ver, &game.runtime_version) {
                update_available = true;
                break;
            }
        }
    }
    // Extension update detection (no downloads): shared store extensions
    // that an installed game needs, resolved through versions.json, plus
    // every installed game's own catalog extensions.
    let mut extension_updates = Vec::new();
    if installed.iter().any(|g| g.entry.block_ads) {
        if let Some((installed_version, spec)) = crate::adblock::pending_update(client).await {
            extension_updates.push(ExtensionUpdateView {
                slug: spec.slug.to_string(),
                title: spec.title.to_string(),
                game_id: None,
                game_name: None,
                installed_version,
                latest_version: Some(spec.version),
            });
        }
    }
    if installed
        .iter()
        .any(|g| g.entry.embed && g.entry.embed_ignore_x_frame)
    {
        if let Some((installed_version, spec)) = crate::xframe::pending_update(client).await {
            extension_updates.push(ExtensionUpdateView {
                slug: spec.slug.to_string(),
                title: spec.title.to_string(),
                game_id: None,
                game_name: None,
                installed_version,
                latest_version: Some(spec.version),
            });
        }
    }
    for game in &installed {
        if game.entry.extensions.is_empty() {
            continue;
        }
        let Ok(dir) = games::game_dir(game) else {
            continue;
        };
        for extension in &game.entry.extensions {
            if crate::game_extension::update_available(&dir, extension) {
                let latest = extension.version.trim();
                extension_updates.push(ExtensionUpdateView {
                    slug: extension.id.clone(),
                    title: extension.title().to_string(),
                    game_id: Some(game.entry.id.clone()),
                    game_name: Some(game.entry.name.clone()),
                    installed_version: crate::game_extension::installed_version(&dir, extension),
                    latest_version: (!latest.is_empty()).then(|| latest.to_string()),
                });
            }
        }
    }
    let extension_update_available = !extension_updates.is_empty();
    RuntimeStatus {
        latest_version,
        cached_versions,
        update_available,
        extension_update_available,
        extension_updates,
        offline,
        error,
        data_dir: util::app_data_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        platform: runtime::platform_key().unwrap_or("unknown").to_string(),
    }
}

/// Guards against overlapping background link-metadata enrichment passes.
static CATALOG_ENRICHING: AtomicBool = AtomicBool::new(false);

/// Fetch fresh link metadata (page previews/icons) for games whose cache
/// entry is missing or stale — off the catalog-load critical path. The
/// catalog JSON itself is returned and cached first; when enrichment
/// finishes the frontend re-reads the cache via `catalog-enriched`.
/// Metadata has its own 7-day TTL, so a manual catalog refresh never
/// forces a full re-fetch of every game page here.
fn spawn_catalog_enrichment(app: AppHandle, games: Vec<GameEntry>, fetched_at: u64) {
    if games.is_empty() || !catalog::metadata_stale(&games) {
        return;
    }
    if CATALOG_ENRICHING.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let client = util::http_client();
        let enriched = catalog::enrich_games(&client, games, false).await;
        // Persist onto whatever catalog is cached now: a newer catalog load
        // may have landed while this pass was fetching, and its (fresher)
        // JSON must win — only the refreshed link metadata carries over.
        match catalog::cached_response(false) {
            Ok(mut current) => {
                catalog::apply_cached_metadata(&mut current.games);
                let merged = Catalog {
                    schema_version: 1,
                    games: current.games,
                };
                let _ = catalog::save_cache(&merged, current.fetched_at).await;
                let _ = games::sync_installed_with_catalog(&merged.games);
            }
            Err(_) => {
                let merged = Catalog {
                    schema_version: 1,
                    games: enriched,
                };
                let _ = catalog::save_cache(&merged, fetched_at).await;
                let _ = games::sync_installed_with_catalog(&merged.games);
            }
        }
        CATALOG_ENRICHING.store(false, Ordering::SeqCst);
        let _ = app.emit("catalog-enriched", ());
    });
}

#[tauri::command]
pub async fn load_catalog(
    app: AppHandle,
    force: Option<bool>,
) -> Result<CatalogResponse, String> {
    // `force` used to bypass the link-metadata TTL and re-fetch every game
    // page before returning — that is what made a refresh take ages.
    // Enrichment is now background/on-demand (see spawn_catalog_enrichment);
    // a refresh means: fetch the JSON, cache it, return it.
    let _ = force;
    let client = util::http_client();
    let sources = catalog::catalog_urls();
    if sources.is_empty() {
        return Ok(CatalogResponse {
            games: Vec::new(),
            sources,
            offline: false,
            fetched_at: util::now_unix(),
        });
    }

    // Fetch sources concurrently; merge in source order so earlier sources
    // still win duplicate game ids.
    let indexed: Vec<(usize, String)> = sources.iter().cloned().enumerate().collect();
    let mut results: Vec<(usize, String, Result<Catalog, String>)> =
        stream::iter(indexed)
            .map(|(index, url)| {
                let client = client.clone();
                async move {
                    let result = catalog::fetch_remote(&client, &url).await;
                    (index, url, result)
                }
            })
            .buffer_unordered(4)
            .collect()
            .await;
    results.sort_by_key(|(index, _, _)| *index);

    let mut games = Vec::new();
    let mut seen = HashSet::new();
    let mut any_ok = false;
    let mut last_error = String::new();
    for (_index, url, result) in results {
        match result {
            Ok(remote) => {
                any_ok = true;
                for game in remote.games {
                    if seen.insert(game.id.clone()) {
                        games.push(game);
                    }
                }
            }
            Err(err) => last_error = format!("{url}: {err}"),
        }
    }

    if !any_ok {
        return match catalog::cached_response(true) {
            Ok(response) => {
                let _ = games::sync_installed_with_catalog(&response.games);
                spawn_catalog_enrichment(
                    app,
                    response.games.clone(),
                    response.fetched_at,
                );
                Ok(response)
            }
            Err(_) => Err(format!("Could not load the catalog: {last_error}")),
        };
    }

    let fetched_at = util::now_unix();
    // Cached link metadata only (disk, no network) — fresh page fetches
    // happen in the background pass spawned below.
    catalog::apply_cached_metadata(&mut games);
    let merged = Catalog {
        schema_version: 1,
        games,
    };
    let _ = catalog::save_cache(&merged, fetched_at).await;
    let _ = games::sync_installed_with_catalog(&merged.games);
    spawn_catalog_enrichment(app, merged.games.clone(), fetched_at);
    Ok(CatalogResponse {
        games: merged.games,
        sources,
        offline: false,
        fetched_at,
    })
}

/// Enrich one game's link metadata on demand (detail page): uses the cache
/// while fresh, otherwise fetches just that page. The patched entry is
/// written back to the catalog cache and returned.
#[tauri::command]
pub async fn refresh_game_metadata(game_id: String) -> Result<GameEntry, String> {
    let entry = catalog::find_cached_game(&game_id)?.ok_or_else(|| {
        format!("Game '{game_id}' was not found in the catalog. Refresh the catalog and try again.")
    })?;
    let client = util::http_client();
    let enriched = catalog::enrich_one(&client, entry).await;
    catalog::update_cached_game(&enriched).await?;
    let _ = games::sync_installed_with_catalog(std::slice::from_ref(&enriched));
    Ok(enriched)
}

/// Return the catalog from the local cache immediately, without touching the
/// network, so the store can render its list while a refresh runs in the
/// background.
#[tauri::command]
pub fn load_cached_catalog() -> Option<CatalogResponse> {
    catalog::cached_response(false).ok().map(|response| {
        let _ = games::sync_installed_with_catalog(&response.games);
        response
    })
}

#[tauri::command]
pub fn get_catalog_sources() -> Vec<String> {
    catalog::catalog_urls()
}

#[tauri::command]
pub fn save_catalog_sources(sources: Vec<String>) -> Result<Vec<String>, String> {
    catalog::save_catalog_urls(&sources)
}

#[tauri::command]
pub fn list_installed() -> Result<Vec<InstalledGame>, String> {
    games::installed_games()
}

#[tauri::command]
pub async fn install_game(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
) -> Result<InstalledGame, String> {
    let _download_guard = crate::background::begin_download();
    let _guard = state.op_lock.lock().await;
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let _ = &app;
    let entry: GameEntry = catalog::find_cached_game(&game_id)?.ok_or_else(|| {
        format!("Game '{game_id}' was not found in the catalog. Refresh the catalog and try again.")
    })?;
    // iOS/iPadOS runs on WebKit, which cannot load Chrome extensions. A game
    // that needs them is refused here, and the store shows the same reason as
    // a popup before even calling this.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if !entry.extensions.is_empty() {
        return Err(format!(
            "{} needs browser extensions, which iOS/iPadOS does not support.",
            entry.name
        ));
    }
    let client = util::http_client();
    let existing = games::find_installed(&game_id)?;
    if let Some(game) = &existing {
        if launcher::is_installed_game_running(game)? {
            return Err(format!(
                "{} is running. Close it before reinstalling or repairing it.",
                game.entry.name
            ));
        }
    }
    // Resolve the game's folder up front so its own extensions can land in
    // it alongside the runtime download below.
    let folder = match &existing {
        Some(g) if games::game_dir(g).map(|d| d.is_dir()).unwrap_or(false) => g.folder.clone(),
        _ => games::unique_folder_for(&entry)?,
    };
    let dir = util::games_dir()?.join(&folder);

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let source = runtime::resolve_runtime_source(&client).await?;

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if let Err(err) =
        runtime::ensure_cached(Some(&app), &client, &source, "install", Some(&game_id)).await
    {
        emit_error_progress(&app, "install", Some(&game_id), Some(&source.version), &err);
        return Err(err);
    }

    // Extensions download with the runtime (additional tracked downloads),
    // including re-downloads when the hosted builds have been updated.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    prefetch_extensions(
        &app,
        &client,
        entry.block_ads,
        entry.embed && entry.embed_ignore_x_frame,
        Some(&game_id),
    )
    .await;
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    prefetch_game_extensions(&app, &client, &entry, &dir, &game_id).await;

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    runtime::emit_progress(
        &app,
        ProgressEvent {
            kind: "install".to_string(),
            game_id: Some(game_id.clone()),
            version: Some(source.version.clone()),
            stage: "linking".to_string(),
            downloaded: 0,
            total: None,
            message: Some(format!("Installing {}", entry.name)),
        },
    );

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fs::create_dir_all(dir.join("profile"))
        .map_err(|e| format!("Could not create the game folder: {e}"))?;

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let cached_dir = runtime::cached_version_dir(&source.version)?;
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    runtime::link_runtime(&cached_dir, &dir)?;

    let icon = match games::download_icon(&client, &entry, &dir).await {
        Ok(path) => Some(path),
        Err(_) => games::find_saved_icon(&dir),
    };
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let _ = &icon;

    let installed = InstalledGame {
        entry: entry.clone(),
        folder,
        runtime_version: {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            { String::new() }
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            { source.version.clone() }
        },
        installed_at: existing
            .as_ref()
            .map(|g| g.installed_at)
            .unwrap_or_else(util::now_unix),
        last_launched_at: existing.as_ref().and_then(|g| g.last_launched_at),
        assets_prefetched: false,
    };
    games::save_installed(&installed)?;
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    launcher::apply_gpu_preferences(Some(&launcher::runtime_exe_in(&dir)));

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if let Err(err) = shortcuts::create_shortcuts(&installed, icon.as_deref()) {
        runtime::emit_progress(
            &app,
            ProgressEvent {
                kind: "install".to_string(),
                game_id: Some(game_id.clone()),
                version: Some(source.version.clone()),
                stage: "warning".to_string(),
                downloaded: 0,
                total: None,
                message: Some(format!("Shortcuts could not be created: {err}")),
            },
        );
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        // Flagged games download their assets once per install in the
        // background (headless run against the finished profile). A repair
        // counts as a fresh attempt, so it clears any failed marker first.
        if entry.prefetch_assets {
            crate::asset_prefetch::clear_failed_marker(&dir);
            if !util::load_settings().play_without_asset_download {
                crate::asset_prefetch::spawn_prefetch(app.clone(), game_id.clone());
            }
        }
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    runtime::emit_progress(
        &app,
        ProgressEvent {
            kind: "install".to_string(),
            game_id: Some(game_id),
            version: Some(source.version),
            stage: "done".to_string(),
            downloaded: 0,
            total: None,
            message: Some(format!("{} installed", entry.name)),
        },
    );
    Ok(installed)
}

#[tauri::command]
pub async fn uninstall_game(state: State<'_, AppState>, game_id: String) -> Result<(), String> {
    let _guard = state.op_lock.lock().await;
    let game = games::find_installed(&game_id)?
        .ok_or_else(|| format!("Game '{game_id}' is not installed."))?;
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if launcher::is_installed_game_running(&game)? {
        return Err(format!(
            "{} is running. Close it before uninstalling it.",
            game.entry.name
        ));
    }
    shortcuts::remove_shortcuts(&game);
    let dir = games::game_dir(&game)?;
    if dir.is_dir() {
        fs::remove_dir_all(&dir).map_err(|e| {
            format!("Could not remove the game folder (is the game still running?): {e}")
        })?;
    }
    Ok(())
}

#[tauri::command]
pub async fn launch_game(app: AppHandle, game_id: String) -> Result<Option<String>, String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = &app;
        let game = games::find_installed(&game_id)?
            .ok_or_else(|| format!("Game '{game_id}' is not installed."))?;
        Ok(Some(game.entry.url))
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        // A flagged game whose one-time asset download hasn't finished
        // (install finished before the feature, was interrupted, …) runs
        // that download first instead of opening half-loaded — unless the
        // user turned on "open anyway". A failed download never blocks the
        // launch: the game downloads on this first real open instead.
        let needs = games::find_installed(&game_id)?
            .map(|game| {
                crate::asset_prefetch::needs_prefetch(&game)
                    && !util::load_settings().play_without_asset_download
            })
            .unwrap_or(false);
        if needs {
            let _download_guard = crate::background::begin_download();
            let (tx, rx) = tokio::sync::oneshot::channel();
            let app2 = app.clone();
            let id2 = game_id.clone();
            std::thread::spawn(move || {
                let _ = tx.send(crate::asset_prefetch::run_and_emit(&app2, &id2));
            });
            match rx.await {
                Ok(Ok(())) | Ok(Err(_)) => {}
                Err(err) => util::log_launch_error(
                    &game_id,
                    &format!("Asset pre-download task ended unexpectedly: {err}"),
                ),
            }
        }
        launcher::launch_installed_game(&game_id)?;
        Ok(None)
    }
}

/// Games open in their own Chromium window on the desktop shells.
#[tauri::command]
pub fn open_game_view(app: AppHandle, url: String) -> Result<(), String> {
    let _ = (app, url);
    Err("Games open in their own window on this platform.".to_string())
}

#[tauri::command]
pub fn close_game_view(app: AppHandle) -> Result<(), String> {
    let _ = app;
    Ok(())
}

#[tauri::command]
pub fn skip_asset_download(game_id: String) -> Result<bool, String> {
    crate::asset_prefetch::skip_prefetch(&game_id)
}

#[tauri::command]
pub fn running_games() -> Result<Vec<String>, String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    { Ok(Vec::new()) }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    { launcher::running_installed_games() }
}

#[tauri::command]
pub async fn close_game(game_id: String) -> Result<(), String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    { let _ = game_id; Ok(()) }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    { launcher::close_installed_game(&game_id) }
}

#[tauri::command]
pub async fn get_runtime_status() -> Result<RuntimeStatus, String> {
    let client = util::http_client();
    Ok(build_status(&client, None).await)
}

#[tauri::command]
pub async fn update_runtimes(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<RuntimeStatus, String> {
    let _download_guard = crate::background::begin_download();
    let _guard = state.op_lock.lock().await;
    let client = util::http_client();
    let latest_result = runtime::fetch_latest(&client).await;
    // Chromium update failures are collected here instead of bailing out so
    // the extension update check below always runs — a stale uBlock or
    // per-game extension should still refresh when the Chromium source is
    // unreachable or its download fails.
    let mut runtime_error: Option<String> = None;
    if let Ok(latest) = &latest_result {
        let chromium_run = async {
            let installed = games::installed_games()?;
            let mut needs_update = Vec::new();
            for game in &installed {
                let dir = games::game_dir(game)?;
                let exe_missing = !launcher::runtime_exe_in(&dir).is_file();
                if exe_missing || runtime::is_newer(&latest.version, &game.runtime_version) {
                    needs_update.push(game.clone());
                }
            }
            if needs_update.is_empty() {
                return Ok::<(), String>(());
            }
            if let Err(err) =
                runtime::ensure_cached(Some(&app), &client, latest, "runtime", None).await
            {
                emit_error_progress(&app, "runtime", None, Some(&latest.version), &err);
                return Err(err);
            }

            let cached_dir = runtime::cached_version_dir(&latest.version)?;
            for game in &needs_update {
                let game_id = game.entry.id.clone();
                runtime::emit_progress(
                    &app,
                    ProgressEvent {
                        kind: "runtime".to_string(),
                        game_id: Some(game_id.clone()),
                        version: Some(latest.version.clone()),
                        stage: "linking".to_string(),
                        downloaded: 0,
                        total: None,
                        message: Some(format!("Updating {} runtime", game.entry.name)),
                    },
                );
                let dir = games::game_dir(game)?;
                runtime::link_runtime(&cached_dir, &dir)?;
                let mut updated = game.clone();
                updated.runtime_version = latest.version.clone();
                games::save_installed(&updated)?;
                launcher::apply_gpu_preferences(Some(&launcher::runtime_exe_in(&dir)));
            }

            let used: HashSet<String> = games::installed_games()?
                .into_iter()
                .map(|g| g.runtime_version)
                .collect();
            for version in runtime::cached_versions().unwrap_or_default() {
                if version != latest.version && !used.contains(&version) {
                    if let Ok(dir) = runtime::cached_version_dir(&version) {
                        let _ = fs::remove_dir_all(dir);
                    }
                }
            }

            runtime::emit_progress(
                &app,
                ProgressEvent {
                    kind: "runtime".to_string(),
                    game_id: None,
                    version: Some(latest.version.clone()),
                    stage: "done".to_string(),
                    downloaded: 0,
                    total: None,
                    message: Some(format!("Chromium updated to {}", latest.version)),
                },
            );
            Ok::<(), String>(())
        };
        if let Err(err) = chromium_run.await {
            runtime_error = Some(err);
        }
    }

    // Extension update check: runs even when Chromium is already current
    // (including the silent startup check), re-downloading any extension
    // whose hosted version/checksum in versions.json has changed.
    let installed_now = games::installed_games()?;
    prefetch_extensions(
        &app,
        &client,
        installed_now.iter().any(|g| g.entry.block_ads),
        installed_now
            .iter()
            .any(|g| g.entry.embed && g.entry.embed_ignore_x_frame),
        None,
    )
    .await;

    // Per-game extensions: refresh each installed game's own extensions when
    // the catalog's URL/checksum/version changed (this also covers the
    // silent startup check, so catalog updates apply without reinstalling).
    for game in &installed_now {
        if game.entry.extensions.is_empty() {
            continue;
        }
        let Ok(dir) = games::game_dir(game) else {
            continue;
        };
        let game_id = game.entry.id.clone();
        prefetch_game_extensions(&app, &client, &game.entry, &dir, &game_id).await;
    }

    match runtime_error {
        Some(err) => Err(err),
        None => Ok(build_status(&client, Some(latest_result)).await),
    }
}

fn validate_version_name(version: &str) -> Result<(), String> {
    if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return Err("Invalid runtime version.".to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn remove_runtime_version(
    state: State<'_, AppState>,
    version: String,
) -> Result<(), String> {
    validate_version_name(&version)?;
    let _guard = state.op_lock.lock().await;
    let in_use: Vec<String> = games::installed_games()?
        .into_iter()
        .filter(|g| g.runtime_version == version)
        .map(|g| g.entry.name)
        .collect();
    if !in_use.is_empty() {
        return Err(format!(
            "Chromium {version} is still used by: {}. Uninstall those games or update their runtime first.",
            in_use.join(", ")
        ));
    }
    let dir = runtime::cached_version_dir(&version)?;
    if dir.is_dir() {
        fs::remove_dir_all(&dir).map_err(|e| format!("Could not remove cached runtime: {e}"))?;
    }
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct AppSettingsView {
    pub dedicated_graphics: bool,
    pub hybrid_graphics: bool,
    pub play_without_asset_download: bool,
}

fn app_settings_view() -> AppSettingsView {
    let settings = util::load_settings();
    AppSettingsView {
        dedicated_graphics: settings.dedicated_graphics,
        hybrid_graphics: launcher::is_hybrid_graphics(),
        play_without_asset_download: settings.play_without_asset_download,
    }
}

#[tauri::command]
pub fn get_app_settings() -> AppSettingsView {
    app_settings_view()
}

#[tauri::command]
pub fn set_dedicated_graphics(enabled: bool) -> Result<AppSettingsView, String> {
    let mut settings = util::load_settings();
    settings.dedicated_graphics = enabled;
    util::save_settings(&settings)?;
    // Store only: apply the Windows GPU preference for the store
    // executable. Games are never affected by this setting (Linux store
    // rendering picks it up on next launch via apply_store_gpu_env).
    launcher::apply_gpu_preferences(None);
    Ok(app_settings_view())
}

#[tauri::command]
pub fn set_play_without_asset_download(enabled: bool) -> Result<AppSettingsView, String> {
    let mut settings = util::load_settings();
    settings.play_without_asset_download = enabled;
    util::save_settings(&settings)?;
    Ok(app_settings_view())
}

#[tauri::command]
pub fn get_app_version() -> String {
    updater::current_version().to_string()
}

#[tauri::command]
pub fn get_platform() -> &'static str {
    if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "android") {
        "android"
    } else {
        "desktop"
    }
}

#[tauri::command]
pub async fn check_for_update() -> Result<updater::UpdateInfo, String> {
    let client = util::http_client();
    updater::check(&client).await
}

#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    let _download_guard = crate::background::begin_download();
    let client = util::http_client();
    updater::install(&app, &client).await
}

#[derive(Serialize)]
pub struct ClearCacheResult {
    pub bytes_freed: u64,
    pub removed: u32,
}

/// Clear re-downloadable caches: the catalog cache, the link-preview
/// (image/icon metadata) cache, downloaded store-extension archives, and
/// downloaded update installers. Installed games are never touched — their
/// folders under `games/`, the runtime cache, settings, catalog sources,
/// and the extracted shared extensions all stay put. (Unused Chromium
/// runtimes have their own button: `clean_runtime_cache`.)
fn cache_targets() -> Vec<std::path::PathBuf> {
    let mut targets = Vec::new();
    if let Ok(path) = util::catalog_cache_path() {
        targets.push(path);
    }
    if let Ok(path) = crate::linkmeta::cache_path() {
        targets.push(path);
    }
    if let Ok(path) = crate::extension_fetch::archives_dir() {
        targets.push(path);
    }
    if let Ok(path) = updater::updates_dir() {
        targets.push(path);
    }
    targets
}

#[tauri::command]
pub async fn clear_caches(state: State<'_, AppState>) -> Result<ClearCacheResult, String> {
    let _guard = state.op_lock.lock().await;
    let targets = cache_targets();
    let mut bytes_freed = 0u64;
    let mut removed = 0u32;
    for target in targets {
        if !target.exists() {
            continue;
        }
        bytes_freed += if target.is_dir() {
            util::dir_size(&target)
        } else {
            std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0)
        };
        let ok = if target.is_dir() {
            fs::remove_dir_all(&target).is_ok()
        } else {
            fs::remove_file(&target).is_ok()
        };
        if ok {
            removed += 1;
        }
    }
    Ok(ClearCacheResult {
        bytes_freed,
        removed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_cache_targets_never_include_games_or_config() {
        let targets = cache_targets();
        assert_eq!(targets.len(), 4);
        let games_dir = util::games_dir().unwrap();
        let runtime_dir = util::runtime_cache_dir().unwrap();
        let settings = util::settings_path().unwrap();
        let sources = util::catalog_sources_path().unwrap();
        for target in &targets {
            assert!(
                !target.starts_with(&games_dir),
                "clear cache must not touch installed games: {target:?}"
            );
            assert!(
                !target.starts_with(&runtime_dir),
                "clear cache must not touch runtimes: {target:?}"
            );
            assert_ne!(target, &settings);
            assert_ne!(target, &sources);
        }
        let names: HashSet<String> = targets
            .iter()
            .map(|p| {
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert!(names.contains("catalog-cache.json"));
        assert!(names.contains("link-preview-cache.json"));
        assert!(names.contains(".archives"));
        assert!(names.contains("updates"));
    }
}

#[tauri::command]
pub async fn clean_runtime_cache(state: State<'_, AppState>) -> Result<u32, String> {
    let _guard = state.op_lock.lock().await;
    let used: HashSet<String> = games::installed_games()?
        .into_iter()
        .map(|g| g.runtime_version)
        .collect();
    let mut removed = 0u32;
    for version in runtime::cached_versions().unwrap_or_default() {
        if used.contains(&version) {
            continue;
        }
        if let Ok(dir) = runtime::cached_version_dir(&version) {
            if fs::remove_dir_all(&dir).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}
