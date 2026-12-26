#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use crate::util::{self, ProgressEvent};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

const REMOTE_MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/HKHOP/webgames-store/main/extensions/versions.json";
const REMOTE_BASE_URL: &str =
    "https://raw.githubusercontent.com/HKHOP/webgames-store/main/extensions";

/// An extension archive hosted in this repository's `extensions/` folder and
/// fetched over HTTPS during install / runtime update. `url`/`sha256` start
/// from the pinned fallback in code and are overridden by the hosted
/// `versions.json` when it lists a newer/different build, so updating an
/// extension only requires updating the file + manifest in the repo.
pub struct ExtensionSpec {
    pub slug: &'static str,
    pub title: &'static str,
    pub version: String,
    pub file_name: String,
    pub url: String,
    pub sha256: String,
    pub max_bytes: u64,
}

#[derive(Debug, Deserialize)]
struct RemoteExtension {
    version: String,
    sha256: String,
    file: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct InstalledMarker {
    version: String,
    sha256: String,
}

fn marker_path(slug: &str) -> Option<PathBuf> {
    Some(
        util::app_data_dir()
            .ok()?
            .join("extensions")
            .join(format!("{slug}.installed.json")),
    )
}

pub fn marker_matches(slug: &str, version: &str, sha256: &str) -> bool {
    let Some(path) = marker_path(slug) else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(marker) = serde_json::from_str::<InstalledMarker>(&text) else {
        return false;
    };
    marker.version == version && marker.sha256 == sha256
}

pub fn write_marker(slug: &str, version: &str, sha256: &str) -> Result<(), String> {
    let path = marker_path(slug)
        .ok_or_else(|| "Could not determine the extension marker path.".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create the extension folder: {e}"))?;
    }
    let marker = InstalledMarker {
        version: version.to_string(),
        sha256: sha256.to_string(),
    };
    let bytes = serde_json::to_vec_pretty(&marker).map_err(|e| e.to_string())?;
    std::fs::write(&path, bytes)
        .map_err(|e| format!("Could not record the installed extension version: {e}"))
}

/// Check the hosted `versions.json` for an updated build of this extension.
/// Any fetch/parse problem falls back to the pinned spec built into the app.
/// Returns whether the hosted manifest actually answered, so callers can
/// adopt legacy (marker-less) installs silently while it is unreachable.
pub async fn resolve_spec(
    client: &reqwest::Client,
    mut spec: ExtensionSpec,
) -> (ExtensionSpec, bool) {
    let Ok(response) = client
        .get(REMOTE_MANIFEST_URL)
        .timeout(Duration::from_secs(20))
        .send()
        .await
    else {
        return (spec, false);
    };
    if response.url().host_str() != Some("raw.githubusercontent.com") {
        return (spec, false);
    }
    let Ok(response) = response.error_for_status() else {
        return (spec, false);
    };
    let Ok(bytes) = response.bytes().await else {
        return (spec, false);
    };
    let Ok(manifest) =
        serde_json::from_slice::<BTreeMap<String, RemoteExtension>>(&bytes)
    else {
        return (spec, false);
    };
    let Some(remote) = manifest.get(spec.slug) else {
        return (spec, false);
    };
    let valid_file = !remote.file.is_empty()
        && !remote.file.contains('/')
        && !remote.file.contains('\\')
        && !remote.file.contains("..")
        && (remote.file.ends_with(".zip") || remote.file.ends_with(".crx"));
    let valid_sha = remote.sha256.len() == 64
        && remote
            .sha256
            .chars()
            .all(|c| c.is_ascii_hexdigit());
    if !valid_file || !valid_sha || remote.version.is_empty() {
        return (spec, false);
    }
    spec.version = remote.version.clone();
    spec.sha256 = remote.sha256.to_lowercase();
    spec.file_name = remote.file.clone();
    spec.url = format!("{REMOTE_BASE_URL}/{}", remote.file);
    (spec, true)
}

pub fn emit_progress(
    app: Option<&AppHandle>,
    spec: &ExtensionSpec,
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
                version: Some(spec.slug.to_string()),
                stage: stage.to_string(),
                downloaded,
                total,
                message: Some(message.to_string()),
            },
        );
    }
}

fn file_sha256_matches(path: &std::path::Path, expected: &str) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    let digest = Sha256::digest(&bytes);
    format!("{digest:x}") == expected
}

/// Folder holding downloaded extension archives (the extracted copies and
/// installed markers next to it are the installed extensions, not cache).
pub(crate) fn archives_dir() -> Result<PathBuf, String> {
    Ok(util::app_data_dir()?.join("extensions").join(".archives"))
}

async fn download_inner(
    app: Option<&AppHandle>,
    client: &reqwest::Client,
    spec: &ExtensionSpec,
    game_id: Option<&str>,
) -> Result<PathBuf, String> {
    let dir = archives_dir()?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Could not create the extension cache folder: {e}"))?;
    let dest = dir.join(&spec.file_name);
    if dest.is_file() && file_sha256_matches(&dest, &spec.sha256) {
        return Ok(dest);
    }

    // No request timeout: reqwest's `.timeout()` covers the whole body
    // download, which aborts large archives on slow connections mid-stream.
    let response = client
        .get(&spec.url)
        .send()
        .await
        .map_err(|e| format!("Could not download {}: {e}", spec.title))?;
    if response.url().host_str() != Some("raw.githubusercontent.com") {
        return Err(format!(
            "{} download redirected to an untrusted host.",
            spec.title
        ));
    }
    let response = response
        .error_for_status()
        .map_err(|e| format!("{} download failed: {e}", spec.title))?;
    let total = response.content_length();
    if let Some(length) = total {
        if length > spec.max_bytes {
            return Err(format!(
                "The {} download is unexpectedly large.",
                spec.title
            ));
        }
    }
    let mut stream = response.bytes_stream();
    let part = dir.join(format!(".{}-{}.part", spec.slug, std::process::id()));
    let _ = tokio::fs::remove_file(&part).await;
    let mut file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| format!("Could not create the {} download file: {e}", spec.title))?;

    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    emit_progress(
        app,
        spec,
        game_id,
        "downloading",
        0,
        total,
        &format!("Downloading {}", spec.title),
    );
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("{} download interrupted: {e}", spec.title))?;
        if downloaded + chunk.len() as u64 > spec.max_bytes {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!(
                "The {} download is unexpectedly large.",
                spec.title
            ));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Could not write the {} download: {e}", spec.title))?;
        downloaded += chunk.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(120) {
            emit_progress(
                app,
                spec,
                game_id,
                "downloading",
                downloaded,
                total,
                &format!("Downloading {}", spec.title),
            );
            last_emit = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|e| format!("Could not finish the {} download: {e}", spec.title))?;
    drop(file);

    let actual = format!("{:x}", hasher.finalize());
    if actual != spec.sha256 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(format!(
            "The {} download did not match its pinned checksum and was discarded.",
            spec.title
        ));
    }
    let _ = tokio::fs::remove_file(&dest).await;
    tokio::fs::rename(&part, &dest)
        .await
        .map_err(|e| format!("Could not save the {} download: {e}", spec.title))?;
    emit_progress(
        app,
        spec,
        game_id,
        "downloading",
        downloaded,
        total,
        &format!("Downloaded {}", spec.title),
    );
    Ok(dest)
}

/// Download (or reuse the verified cached archive for) an extension,
/// reporting progress as a tracked `extension` download.
pub async fn download_extension(
    app: Option<&AppHandle>,
    client: &reqwest::Client,
    spec: &ExtensionSpec,
    game_id: Option<&str>,
) -> Result<PathBuf, String> {
    match download_inner(app, client, spec, game_id).await {
        Ok(path) => Ok(path),
        Err(err) => {
            emit_progress(app, spec, game_id, "error", 0, None, &err);
            Err(err)
        }
    }
}
