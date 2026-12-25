//! Per-game Chrome extensions declared in a catalog entry's `extensions`
//! list. Unlike the shared ad-blocker / X-Frame extensions, these live inside
//! one game's own folder (`extensions/<id>/`), are downloaded with that game
//! (install/repair and the startup runtime-update check), and are loaded only
//! for that game's profile. Launch paths only read the already-downloaded
//! copy; they never download.

use crate::catalog::GameExtension;
use crate::util::ProgressEvent;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

const MAX_ARCHIVE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct InstalledMarker {
    url: String,
    sha256: String,
    version: String,
}

/// Folder the extracted extension lives in — only ever inside this game.
pub fn extension_dir(game_dir: &Path, extension: &GameExtension) -> PathBuf {
    game_dir.join("extensions").join(&extension.id)
}

fn marker_path(game_dir: &Path, extension: &GameExtension) -> PathBuf {
    game_dir
        .join("extensions")
        .join(format!("{}.json", extension.id))
}

fn emit(
    app: Option<&AppHandle>,
    extension: &GameExtension,
    game_id: Option<&str>,
    stage: &str,
    downloaded: u64,
    total: Option<u64>,
    message: &str,
) {
    if let Some(app) = app {
        let _ = app.emit(
            "store-progress",
            ProgressEvent {
                kind: "extension".to_string(),
                game_id: game_id.map(str::to_string),
                version: Some(extension.id.clone()),
                stage: stage.to_string(),
                downloaded,
                total,
                message: Some(message.to_string()),
            },
        );
    }
}

fn marker_matches(game_dir: &Path, extension: &GameExtension) -> bool {
    let Ok(text) = fs::read_to_string(marker_path(game_dir, extension)) else {
        return false;
    };
    let Ok(marker) = serde_json::from_str::<InstalledMarker>(&text) else {
        return false;
    };
    marker.url == extension.url.trim()
        && marker.sha256.eq_ignore_ascii_case(extension.sha256.trim())
        && marker.version == extension.version.trim()
}

fn write_marker(game_dir: &Path, extension: &GameExtension) -> Result<(), String> {
    let path = marker_path(game_dir, extension);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create the extension folder: {e}"))?;
    }
    let marker = InstalledMarker {
        url: extension.url.trim().to_string(),
        sha256: extension.sha256.trim().to_lowercase(),
        version: extension.version.trim().to_string(),
    };
    let bytes = serde_json::to_vec_pretty(&marker).map_err(|e| e.to_string())?;
    fs::write(&path, bytes)
        .map_err(|e| format!("Could not record the installed extension: {e}"))
}

/// The already-downloaded folder for this game's extension, if present.
/// Launch paths use only this; downloads happen at install/update time.
pub fn cached_extension(game_dir: &Path, extension: &GameExtension) -> Option<PathBuf> {
    let dir = extension_dir(game_dir, extension);
    dir.join("manifest.json").is_file().then_some(dir)
}

fn extract_archive(archive_path: &Path, destination: &Path) -> Result<(), String> {
    let bytes = fs::read(archive_path)
        .map_err(|e| format!("Could not read the downloaded extension: {e}"))?;
    let offset = crate::xframe::crx_zip_offset(&bytes)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes[offset..]))
        .map_err(|e| format!("The downloaded extension archive is invalid: {e}"))?;

    if destination.exists() {
        fs::remove_dir_all(destination)
            .map_err(|e| format!("Could not replace the old extension files: {e}"))?;
    }
    fs::create_dir_all(destination)
        .map_err(|e| format!("Could not create the extension folder: {e}"))?;

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|e| format!("Could not read the downloaded extension: {e}"))?;
        let Some(relative_path) = entry.enclosed_name().map(|path| path.to_path_buf()) else {
            continue;
        };
        if relative_path
            .components()
            .next()
            .map(|part| part.as_os_str() == "_metadata")
            .unwrap_or(false)
        {
            continue;
        }
        let output_path = destination.join(&relative_path);
        if entry.is_dir() {
            fs::create_dir_all(&output_path)
                .map_err(|e| format!("Could not create an extension folder: {e}"))?;
            continue;
        }
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create an extension folder: {e}"))?;
        }
        let mut output = fs::File::create(&output_path)
            .map_err(|e| format!("Could not create an extension file: {e}"))?;
        io::copy(&mut entry, &mut output)
            .map_err(|e| format!("Could not unpack the extension: {e}"))?;
    }

    // Archives sometimes wrap everything in one top-level folder; Chrome
    // needs manifest.json at the extension root, so lift it up if needed.
    if !destination.join("manifest.json").is_file() {
        let wrapped = fs::read_dir(destination)
            .map_err(|e| format!("Could not inspect the extracted extension: {e}"))?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.is_dir() && path.join("manifest.json").is_file());
        if let Some(wrapped) = wrapped {
            for entry in fs::read_dir(&wrapped)
                .map_err(|e| format!("Could not unpack the wrapped extension: {e}"))?
                .flatten()
            {
                let target = destination.join(entry.file_name());
                fs::rename(entry.path(), &target)
                    .map_err(|e| format!("Could not unpack the wrapped extension: {e}"))?;
            }
            let _ = fs::remove_dir_all(&wrapped);
        }
    }

    if !destination.join("manifest.json").is_file() {
        return Err("The downloaded extension did not contain a manifest.json.".to_string());
    }
    Ok(())
}

async fn download_archive(
    app: Option<&AppHandle>,
    client: &reqwest::Client,
    extension: &GameExtension,
    game_id: Option<&str>,
    dest_dir: &Path,
) -> Result<PathBuf, String> {
    let title = extension.title();
    let response = client
        .get(extension.url.trim())
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|e| format!("Could not download {title}: {e}"))?;
    let response = response
        .error_for_status()
        .map_err(|e| format!("{title} download failed: {e}"))?;
    let total = response.content_length();
    if let Some(length) = total {
        if length > MAX_ARCHIVE_BYTES {
            return Err(format!("The {title} download is unexpectedly large."));
        }
    }

    tokio::fs::create_dir_all(dest_dir)
        .await
        .map_err(|e| format!("Could not create the extension folder: {e}"))?;
    let part = dest_dir.join(format!(".{}-{}.part", extension.id, std::process::id()));
    let _ = tokio::fs::remove_file(&part).await;
    let mut file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| format!("Could not create the {title} download file: {e}"))?;

    let expected = extension.sha256.trim().to_lowercase();
    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    emit(app, extension, game_id, "downloading", 0, total, &format!("Downloading {title}"));
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("{title} download interrupted: {e}"))?;
        if downloaded + chunk.len() as u64 > MAX_ARCHIVE_BYTES {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!("The {title} download is unexpectedly large."));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Could not write the {title} download: {e}"))?;
        downloaded += chunk.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(120) {
            emit(app, extension, game_id, "downloading", downloaded, total, &format!("Downloading {title}"));
            last_emit = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|e| format!("Could not finish the {title} download: {e}"))?;
    drop(file);

    if !expected.is_empty() {
        let actual = format!("{:x}", hasher.finalize());
        if actual != expected {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!(
                "The {title} download did not match its pinned checksum and was discarded."
            ));
        }
    }
    emit(app, extension, game_id, "downloading", downloaded, total, &format!("Downloaded {title}"));
    Ok(part)
}

/// Download (or reuse) this game's extension into its own folder, reporting
/// progress as a tracked `extension` download for the game. Re-downloads
/// whenever the catalog's URL/checksum/version differs from the marker.
pub async fn ensure_downloaded(
    app: Option<&AppHandle>,
    client: &reqwest::Client,
    game_dir: &Path,
    extension: &GameExtension,
    game_id: Option<&str>,
) -> Result<PathBuf, String> {
    let dir = extension_dir(game_dir, extension);
    if dir.join("manifest.json").is_file() && marker_matches(game_dir, extension) {
        return Ok(dir);
    }
    let run = async {
        let extensions_root = game_dir.join("extensions");
        let archive = download_archive(app, client, extension, game_id, &extensions_root).await?;
        emit(app, extension, game_id, "extracting", 0, None, &format!("Extracting {}…", extension.title()));
        let extract_dir = dir.clone();
        let archive_for_extract = archive.clone();
        tokio::task::spawn_blocking(move || {
            let result = extract_archive(&archive_for_extract, &extract_dir);
            let _ = fs::remove_file(&archive_for_extract);
            result
        })
        .await
        .map_err(|e| format!("Extension extraction task failed: {e}"))??;
        write_marker(game_dir, extension)?;
        emit(app, extension, game_id, "done", 0, None, &format!("{} ready", extension.title()));
        Ok::<PathBuf, String>(dir)
    };
    match run.await {
        Ok(path) => Ok(path),
        Err(err) => {
            emit(app, extension, game_id, "error", 0, None, &err);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extension() -> GameExtension {
        GameExtension {
            id: "hide-site-ui".to_string(),
            name: "Hide Site UI".to_string(),
            url: "https://example.com/hide.zip".to_string(),
            sha256: String::new(),
            version: "1".to_string(),
        }
    }

    #[test]
    fn extension_lives_inside_the_game_folder() {
        let dir = extension_dir(Path::new("/games/Some Game"), &extension());
        assert!(dir.ends_with("extensions/hide-site-ui"));
    }

    #[test]
    fn marker_round_trips_catalog_fields() {
        let temp = std::env::temp_dir().join(format!(
            "wgs-game-ext-test-{}-{}",
            std::process::id(),
            crate::util::now_unix()
        ));
        let ext = extension();
        write_marker(&temp, &ext).unwrap();
        assert!(marker_matches(&temp, &ext));

        let mut changed = ext.clone();
        changed.version = "2".to_string();
        assert!(!marker_matches(&temp, &changed));

        let _ = fs::remove_dir_all(&temp);
    }
}
