#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use crate::util::{self, ProgressEvent};
use futures_util::StreamExt;
use serde::Deserialize;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

const CFT_LKG_URL: &str =
    "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json";

#[derive(Clone, Debug)]
pub struct RuntimeSource {
    pub version: String,
    pub url: String,
}

#[derive(Deserialize)]
struct LkgResponse {
    channels: HashMap<String, ChannelInfo>,
}

#[derive(Deserialize)]
struct ChannelInfo {
    version: String,
    downloads: ChannelDownloads,
}

#[derive(Deserialize)]
struct ChannelDownloads {
    chrome: Vec<DownloadItem>,
}

#[derive(Deserialize)]
struct DownloadItem {
    platform: String,
    url: String,
}

pub fn platform_key() -> Result<&'static str, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("win64"),
        ("linux", "x86_64") => Ok("linux64"),
        (os, arch) => Err(format!(
            "Unsupported platform for the Chromium runtime: {os}/{arch}"
        )),
    }
}

pub fn runtime_subdir() -> Result<&'static str, String> {
    match platform_key()? {
        "win64" => Ok("chrome-win64"),
        "linux64" => Ok("chrome-linux64"),
        other => Err(format!("Unsupported Chrome for Testing platform: {other}")),
    }
}

pub fn exe_relative() -> Result<String, String> {
    let binary = if cfg!(target_os = "windows") {
        "chrome.exe"
    } else {
        "chrome"
    };
    Ok(format!("{}/{}", runtime_subdir()?, binary))
}

pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let pa: Vec<u64> = a
        .split('.')
        .map(|p| p.trim().parse::<u64>().unwrap_or(0))
        .collect();
    let pb: Vec<u64> = b
        .split('.')
        .map(|p| p.trim().parse::<u64>().unwrap_or(0))
        .collect();
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    compare_versions(candidate, current) == Ordering::Greater
}

fn emit_progress_opt(app: Option<&AppHandle>, event: ProgressEvent) {
    if let Some(app) = app {
        let _ = app.emit("store-progress", event);
    }
}

pub fn emit_progress(app: &AppHandle, event: ProgressEvent) {
    emit_progress_opt(Some(app), event);
}

pub async fn fetch_latest(client: &reqwest::Client) -> Result<RuntimeSource, String> {
    let platform = platform_key()?;
    let response = client
        .get(CFT_LKG_URL)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Could not check Chrome for Testing versions: {e}"))?;
    let response = response
        .error_for_status()
        .map_err(|e| format!("Chrome for Testing version service error: {e}"))?;
    let lkg: LkgResponse = response
        .json()
        .await
        .map_err(|e| format!("Invalid Chrome for Testing version response: {e}"))?;
    let stable = lkg
        .channels
        .get("Stable")
        .ok_or_else(|| "Chrome for Testing response had no Stable channel".to_string())?;
    let item = stable
        .downloads
        .chrome
        .iter()
        .find(|d| d.platform == platform)
        .ok_or_else(|| format!("No Chrome for Testing download for platform {platform}"))?;
    Ok(RuntimeSource {
        version: stable.version.clone(),
        url: item.url.clone(),
    })
}

pub fn cached_version_dir(version: &str) -> Result<PathBuf, String> {
    Ok(util::runtime_cache_dir()?.join(version))
}

pub fn cached_versions() -> Result<Vec<String>, String> {
    let dir = util::runtime_cache_dir()?;
    let exe_rel = exe_relative()?;
    let mut versions = Vec::new();
    let entries = fs::read_dir(&dir).map_err(|e| format!("Could not read runtime cache: {e}"))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if entry.path().join(&exe_rel).is_file() {
            versions.push(name);
        }
    }
    versions.sort_by(|a, b| compare_versions(b, a));
    Ok(versions)
}

pub async fn resolve_runtime_source(client: &reqwest::Client) -> Result<RuntimeSource, String> {
    match fetch_latest(client).await {
        Ok(source) => Ok(source),
        Err(err) => {
            if let Ok(versions) = cached_versions() {
                if let Some(version) = versions.into_iter().next() {
                    return Ok(RuntimeSource {
                        version,
                        url: String::new(),
                    });
                }
            }
            Err(err)
        }
    }
}

async fn download_runtime_zip(
    app: Option<&AppHandle>,
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    kind: &str,
    game_id: Option<&str>,
    version: &str,
) -> Result<(), String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Could not start the Chromium runtime download: {e}"))?;
    let response = response
        .error_for_status()
        .map_err(|e| format!("Chromium runtime download failed: {e}"))?;
    let total = response.content_length();
    let mut stream = response.bytes_stream();

    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("Could not create runtime download folder: {e}"))?;
    }
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("Could not create runtime download file: {e}"))?;

    let mut downloaded = 0u64;
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    emit_progress_opt(
        app,
        ProgressEvent {
            kind: kind.to_string(),
            game_id: game_id.map(str::to_string),
            version: Some(version.to_string()),
            stage: "downloading".to_string(),
            downloaded: 0,
            total,
            message: Some(format!("Downloading Chromium {version}")),
        },
    );

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Chromium runtime download interrupted: {e}"))?;
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Could not write runtime download: {e}"))?;
        downloaded += chunk.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(120) {
            emit_progress_opt(
                app,
                ProgressEvent {
                    kind: kind.to_string(),
                    game_id: game_id.map(str::to_string),
                    version: Some(version.to_string()),
                    stage: "downloading".to_string(),
                    downloaded,
                    total,
                    message: Some(format!("Downloading Chromium {version}")),
                },
            );
            last_emit = Instant::now();
        }
    }

    file.flush()
        .await
        .map_err(|e| format!("Could not finish runtime download: {e}"))?;
    drop(file);
    emit_progress_opt(
        app,
        ProgressEvent {
            kind: kind.to_string(),
            game_id: game_id.map(str::to_string),
            version: Some(version.to_string()),
            stage: "downloading".to_string(),
            downloaded,
            total,
            message: Some(format!("Downloading Chromium {version}")),
        },
    );
    Ok(())
}

#[cfg(unix)]
fn is_chrome_executable_name(name: &str) -> bool {
    matches!(
        name,
        "chrome"
            | "chrome.exe"
            | "chromedriver"
            | "chromedriver.exe"
            | "chrome_crashpad_handler"
            | "chrome_crashpad_handler.exe"
            | "chrome-sandbox"
            | "chrome_sandbox"
            | "chrome-wrapper"
            | "xdg-mime"
            | "xdg-settings"
            | "xdg-open"
    )
}

fn extract_runtime_zip(zip_path: &Path, extract_dir: &Path, exe_rel: &str) -> Result<(), String> {
    if extract_dir.exists() {
        fs::remove_dir_all(extract_dir)
            .map_err(|e| format!("Could not clear old extraction folder: {e}"))?;
    }
    fs::create_dir_all(extract_dir)
        .map_err(|e| format!("Could not create extraction folder: {e}"))?;

    let file =
        fs::File::open(zip_path).map_err(|e| format!("Could not open runtime archive: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Invalid runtime archive: {e}"))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Could not read runtime archive entry: {e}"))?;
        let Some(enclosed) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let out_path = extract_dir.join(&enclosed);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("Could not create extracted folder: {e}"))?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create extracted parent folder: {e}"))?;
        }
        {
            let mut out = fs::File::create(&out_path)
                .map_err(|e| format!("Could not create extracted file: {e}"))?;
            io::copy(&mut entry, &mut out)
                .map_err(|e| format!("Could not extract runtime file: {e}"))?;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = entry.unix_mode().unwrap_or(0o644);
            let name = out_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let is_exec = (mode & 0o111) != 0 || is_chrome_executable_name(&name);
            let final_mode = if is_exec { 0o755 } else { 0o644 };
            let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(final_mode));
        }
        #[cfg(not(unix))]
        {
            let _ = &entry;
        }
    }

    if !extract_dir.join(exe_rel).is_file() {
        return Err(format!(
            "The runtime archive did not contain the expected executable ({exe_rel})"
        ));
    }
    Ok(())
}

pub async fn ensure_cached(
    app: Option<&AppHandle>,
    client: &reqwest::Client,
    source: &RuntimeSource,
    kind: &str,
    game_id: Option<&str>,
) -> Result<PathBuf, String> {
    let final_dir = cached_version_dir(&source.version)?;
    let exe_rel = exe_relative()?;
    if final_dir.join(&exe_rel).is_file() {
        return Ok(final_dir);
    }
    if source.url.trim().is_empty() {
        return Err(format!(
            "Chromium {} is not cached and no download URL is available (are you offline?)",
            source.version
        ));
    }

    let cache_dir = util::runtime_cache_dir()?;
    let part_path = cache_dir.join(format!(".download-{}.zip.part", source.version));
    let zip_path = cache_dir.join(format!(".download-{}.zip", source.version));
    let extract_dir = cache_dir.join(format!(".extract-{}", source.version));
    let _ = fs::remove_file(&part_path);
    let _ = fs::remove_file(&zip_path);

    if let Err(err) = download_runtime_zip(
        app,
        client,
        &source.url,
        &part_path,
        kind,
        game_id,
        &source.version,
    )
    .await
    {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    fs::rename(&part_path, &zip_path)
        .map_err(|e| format!("Could not finalize the runtime download: {e}"))?;

    emit_progress_opt(
        app,
        ProgressEvent {
            kind: kind.to_string(),
            game_id: game_id.map(str::to_string),
            version: Some(source.version.clone()),
            stage: "extracting".to_string(),
            downloaded: 0,
            total: None,
            message: Some(format!("Extracting Chromium {}", source.version)),
        },
    );

    let zip_clone = zip_path.clone();
    let extract_clone = extract_dir.clone();
    let exe_clone = exe_rel.clone();
    let extract_result = tokio::task::spawn_blocking(move || {
        extract_runtime_zip(&zip_clone, &extract_clone, &exe_clone)
    })
    .await
    .map_err(|e| format!("Runtime extraction task failed: {e}"))?;

    let _ = fs::remove_file(&zip_path);
    if let Err(err) = extract_result {
        let _ = fs::remove_dir_all(&extract_dir);
        return Err(err);
    }
    if final_dir.exists() {
        let _ = fs::remove_dir_all(&final_dir);
    }
    fs::rename(&extract_dir, &final_dir)
        .map_err(|e| format!("Could not move extracted runtime into place: {e}"))?;
    Ok(final_dir)
}

fn link_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    let entries = fs::read_dir(src).map_err(|e| format!("Could not read runtime files: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Could not read runtime file entry: {e}"))?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|e| format!("Could not inspect runtime file: {e}"))?;
        if file_type.is_dir() {
            fs::create_dir_all(&dst_path)
                .map_err(|e| format!("Could not create runtime folder: {e}"))?;
            link_dir_recursive(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            let _ = fs::remove_file(&dst_path);
            if fs::hard_link(&src_path, &dst_path).is_err() {
                fs::copy(&src_path, &dst_path)
                    .map_err(|e| format!("Could not copy runtime file: {e}"))?;
            }
        } else if file_type.is_symlink() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                if let Ok(target) = fs::read_link(&src_path) {
                    let _ = fs::remove_file(&dst_path);
                    let _ = symlink(target, &dst_path);
                }
            }
            #[cfg(not(unix))]
            {
                if let Ok(target) = fs::read_link(&src_path) {
                    if target.is_file() {
                        let _ = fs::copy(&target, &dst_path);
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn link_runtime(runtime_dir: &Path, game_dir: &Path) -> Result<(), String> {
    let dest = game_dir.join("runtime");
    if dest.exists() {
        fs::remove_dir_all(&dest)
            .map_err(|e| format!("Could not replace old game runtime: {e}"))?;
    }
    fs::create_dir_all(&dest).map_err(|e| format!("Could not create game runtime folder: {e}"))?;
    link_dir_recursive(runtime_dir, &dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("159.0.1.2", "158.9.9.9"));
        assert!(is_newer("159.0.10.0", "159.0.9.0"));
        assert!(!is_newer("159.0.0.0", "159.0.0.0"));
        assert!(!is_newer("158.0.0.0", "159.0.0.0"));
    }

    #[test]
    #[ignore = "downloads the full Chrome for Testing runtime"]
    fn downloads_extracts_and_links_latest_runtime() {
        let tmp = std::env::temp_dir().join(format!("webgames-store-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        std::env::set_var("XDG_DATA_HOME", &tmp);
        #[cfg(target_os = "windows")]
        std::env::set_var("LOCALAPPDATA", &tmp);

        tauri::async_runtime::block_on(async {
            let client = crate::util::http_client();
            let source = fetch_latest(&client).await.unwrap();
            let cache_dir = ensure_cached(None, &client, &source, "test", None)
                .await
                .unwrap();
            assert!(cache_dir.join(exe_relative().unwrap()).is_file());

            let game_dir = tmp.join("game");
            fs::create_dir_all(&game_dir).unwrap();
            link_runtime(&cache_dir, &game_dir).unwrap();
            let linked = game_dir.join("runtime").join(exe_relative().unwrap());
            assert!(linked.is_file());

            let output = std::process::Command::new(&linked)
                .arg("--version")
                .output()
                .unwrap();
            assert!(output.status.success());
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(
                text.contains(&source.version) || text.contains("Chrome"),
                "unexpected version output: {text}"
            );
            Ok::<(), String>(())
        })
        .unwrap();
        let _ = fs::remove_dir_all(&tmp);
    }
}
