#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use crate::extension_fetch::{
    download_extension, emit_progress, marker_matches, resolve_spec, write_marker, ExtensionSpec,
};
use crate::util;
use serde::Deserialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

const EXTENSION_DIR_NAME: &str = "ublock-origin-lite";
const EXPECTED_VERSION: &str = "2026.1224.1156";

/// Pinned fallback for the uBlock Origin Lite archive hosted in this
/// repository's `extensions/` folder. The hosted `versions.json` overrides
/// this when a newer build is published there.
pub fn spec() -> ExtensionSpec {
    ExtensionSpec {
        slug: EXTENSION_DIR_NAME,
        title: "uBlock Origin Lite",
        version: EXPECTED_VERSION.to_string(),
        file_name: "ublock-origin-lite.zip".to_string(),
        url: "https://raw.githubusercontent.com/HKHOP/webgames-store/main/extensions/ublock-origin-lite.zip"
            .to_string(),
        sha256: "aa92d85e1009ac11a1b18606bf4b43ced278afe4466c271605cfd39d6d660ead".to_string(),
        max_bytes: 32 * 1024 * 1024,
    }
}

#[derive(Deserialize)]
struct ExtensionManifest {
    version: String,
}

fn extension_dir() -> Result<PathBuf, String> {
    Ok(util::app_data_dir()?
        .join("extensions")
        .join(EXTENSION_DIR_NAME))
}

fn installed_version(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join("manifest.json")).ok()?;
    serde_json::from_str::<ExtensionManifest>(&text)
        .ok()
        .map(|manifest| manifest.version)
}

/// The already-downloaded uBlock Origin Lite folder, if any version is
/// unpacked in app data. Launch paths only use the cache; downloads and
/// update checks happen during install / runtime update.
#[cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
pub fn cached_extension() -> Option<PathBuf> {
    let dir = extension_dir().ok()?;
    installed_version(&dir).is_some().then_some(dir)
}

/// Store-extension update detection: returns the installed version and the
/// resolved spec when the downloaded copy is missing or differs from the
/// build the hosted `versions.json` (or the pinned fallback) resolves to.
/// Legacy marker-less installs matching the pinned version count as
/// up to date, mirroring `ensure_downloaded`.
pub async fn pending_update(client: &reqwest::Client) -> Option<(Option<String>, ExtensionSpec)> {
    let dir = extension_dir().ok()?;
    let (spec, from_remote) = resolve_spec(client, spec()).await;
    let installed = installed_version(&dir);
    let up_to_date = installed.as_deref() == Some(spec.version.as_str())
        && (marker_matches(spec.slug, &spec.version, &spec.sha256) || !from_remote);
    (!up_to_date).then_some((installed, spec))
}

fn extract_archive(archive_path: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        fs::remove_dir_all(destination)
            .map_err(|e| format!("Could not replace the old ad blocker files: {e}"))?;
    }
    fs::create_dir_all(destination)
        .map_err(|e| format!("Could not create the ad blocker folder: {e}"))?;

    let file = fs::File::open(archive_path)
        .map_err(|e| format!("Could not open the downloaded ad blocker: {e}"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("The downloaded ad blocker archive is invalid: {e}"))?;

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|e| format!("Could not read the downloaded ad blocker: {e}"))?;
        let Some(relative_path) = entry.enclosed_name().map(|path| path.to_path_buf()) else {
            continue;
        };
        let output_path = destination.join(relative_path);
        if entry.is_dir() {
            fs::create_dir_all(&output_path)
                .map_err(|e| format!("Could not create an ad blocker folder: {e}"))?;
            continue;
        }
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create an ad blocker folder: {e}"))?;
        }
        let mut output = fs::File::create(&output_path)
            .map_err(|e| format!("Could not create an ad blocker file: {e}"))?;
        io::copy(&mut entry, &mut output)
            .map_err(|e| format!("Could not unpack the ad blocker: {e}"))?;
    }

    if !destination.join("manifest.json").is_file() {
        return Err("The downloaded ad blocker did not contain its manifest.".to_string());
    }
    Ok(())
}

/// Download the latest uBlock Origin Lite archive from this repository and
/// unpack it into app data, reporting progress as a tracked download.
/// Re-downloads whenever the hosted version/checksum differs from the
/// installed copy.
pub async fn ensure_downloaded(
    app: Option<&AppHandle>,
    client: &reqwest::Client,
    game_id: Option<&str>,
) -> Result<PathBuf, String> {
    let dir = extension_dir()?;
    let (spec, from_remote) = resolve_spec(client, spec()).await;
    if installed_version(&dir).as_deref() == Some(spec.version.as_str()) {
        if marker_matches(spec.slug, &spec.version, &spec.sha256) {
            return Ok(dir);
        }
        if !from_remote {
            // Legacy install from before markers existed, and the hosted
            // manifest is unreachable: adopt it instead of failing.
            let _ = write_marker(spec.slug, &spec.version, &spec.sha256);
            return Ok(dir);
        }
    }
    let run = async {
        let archive = download_extension(app, client, &spec, game_id).await?;
        emit_progress(
            app,
            &spec,
            game_id,
            "extracting",
            0,
            None,
            "Extracting uBlock Origin Lite…",
        );
        let extract_dir = dir.clone();
        tokio::task::spawn_blocking(move || extract_archive(&archive, &extract_dir))
            .await
            .map_err(|e| format!("Ad blocker extraction task failed: {e}"))??;
        if installed_version(&dir).as_deref() != Some(spec.version.as_str()) {
            return Err("The downloaded ad blocker has an unexpected version.".to_string());
        }
        write_marker(spec.slug, &spec.version, &spec.sha256)?;
        emit_progress(
            app,
            &spec,
            game_id,
            "done",
            0,
            None,
            "uBlock Origin Lite ready",
        );
        Ok(dir)
    };
    match run.await {
        Ok(path) => Ok(path),
        Err(err) => {
            emit_progress(app, &spec, game_id, "error", 0, None, &err);
            Err(err)
        }
    }
}
