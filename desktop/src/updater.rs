#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use crate::runtime;
use crate::util::{self, ProgressEvent};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

const RELEASES_API: &str = "https://api.github.com/repos/HKHOP/webgames-store/releases?per_page=100";
const RELEASES_LATEST_PAGE: &str = "https://github.com/HKHOP/webgames-store/releases/latest";
const RELEASES_ATOM: &str = "https://github.com/HKHOP/webgames-store/releases.atom";
const REPO: &str = "HKHOP/webgames-store";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    /// Set by the web fallback when the rendered release page contains a
    /// forced-update marker (the API path uses `name`/`body` instead).
    #[serde(default)]
    forced_hint: bool,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize, Clone)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub available: bool,
    /// True when the release is marked forced (see `release_is_forced`):
    /// the store locks installs/repairs until the user updates.
    pub forced: bool,
    pub notes: String,
    pub published_at: String,
    pub release_url: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    pub platform: String,
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn platform_key() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unsupported"
    }
}

fn installer_extension() -> &'static str {
    if cfg!(target_os = "windows") {
        "exe"
    } else {
        "AppImage"
    }
}

fn is_platform_installer(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if cfg!(target_os = "windows") {
        lower.ends_with(".exe")
    } else if cfg!(target_os = "linux") {
        lower.ends_with(".appimage")
    } else {
        false
    }
}

fn pick_asset(assets: &[ReleaseAsset]) -> Option<ReleaseAsset> {
    let mut candidates: Vec<&ReleaseAsset> = assets
        .iter()
        .filter(|a| is_platform_installer(&a.name))
        .collect();
    // Prefer the NSIS setup executable when a release also ships other .exe files.
    candidates.sort_by_key(|a| !a.name.to_ascii_lowercase().contains("setup"));
    candidates.first().map(|a| (*a).clone())
}

/// A release is forced when its title contains "forced" or its notes
/// contain an explicit marker (`[forced]`, `forced-update`, or an HTML
/// comment). Mark the release notes with `<!-- forced-update -->` to force
/// every older build to update before installing/repairing again.
fn release_is_forced(name: &str, body: &str) -> bool {
    let title = name.to_lowercase();
    let notes = body.to_lowercase();
    title.contains("forced")
        || notes.contains("[forced]")
        || notes.contains("forced-update")
        || notes.contains("<!-- forced")
}

fn release_version(tag: &str) -> String {
    tag.trim().trim_start_matches(['v', 'V']).to_string()
}

fn release_forced(release: &Release) -> bool {
    release.forced_hint || release_is_forced(&release.name, &release.body)
}

/// Whether any published release newer than `current` and not newer than
/// `latest` is marked forced. A skipped forced update stays required even
/// after a later, non-forced release becomes the latest one, so updating
/// straight to that new latest still counts as taking the forced update.
fn forced_release_since(releases: &[Release], current: &str, latest: &str) -> bool {
    releases.iter().any(|release| {
        if release.draft || release.prerelease {
            return false;
        }
        let version = release_version(&release.tag_name);
        !version.is_empty()
            && runtime::is_newer(&version, current)
            && !runtime::is_newer(&version, latest)
            && release_forced(release)
    })
}

fn release_to_info(release: Release) -> UpdateInfo {
    let current = current_version().to_string();
    let latest = release_version(&release.tag_name);
    let available = !latest.is_empty() && runtime::is_newer(&latest, &current);
    let forced = available && release_forced(&release);
    let asset = pick_asset(&release.assets);
    UpdateInfo {
        current_version: current,
        latest_version: if latest.is_empty() {
            release.tag_name.trim().to_string()
        } else {
            latest
        },
        available,
        forced,
        notes: release.body,
        published_at: release.published_at,
        release_url: release.html_url,
        asset_name: asset.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
        asset_url: asset
            .as_ref()
            .map(|a| a.browser_download_url.clone())
            .unwrap_or_default(),
        asset_size: asset.map(|a| a.size).unwrap_or(0),
        platform: platform_key().to_string(),
    }
}

fn parse_tag_from_release_url(url: &str) -> Option<String> {
    let rest = url.split("/releases/tag/").nth(1)?;
    let tag = rest.split(['?', '#', '/']).next().unwrap_or("").trim();
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

/// Extract asset download links from GitHub's release "expanded assets" HTML.
fn parse_release_assets_html(html: &str, tag: &str) -> Vec<ReleaseAsset> {
    let marker = format!("/releases/download/{tag}/");
    let mut assets = Vec::new();
    let mut search_from = 0;
    while let Some(relative) = html[search_from..].find(&marker) {
        let index = search_from + relative;
        let path_start = html[..index]
            .rfind(['"', '\''])
            .map(|quote| quote + 1)
            .unwrap_or(index);
        let tail = &html[index + marker.len()..];
        let name_end = tail
            .find(|c: char| matches!(c, '"' | '\'' | '<' | '>' | ' ' | '\n' | '\r' | '\t'))
            .unwrap_or(tail.len());
        let raw_name = &tail[..name_end];
        let href_end = index + marker.len() + name_end;
        let href = &html[path_start..href_end];
        if !raw_name.is_empty() && !assets.iter().any(|a: &ReleaseAsset| a.name == raw_name) {
            assets.push(ReleaseAsset {
                name: raw_name.to_string(),
                browser_download_url: format!("https://github.com{href}"),
                size: 0,
            });
        }
        search_from = href_end;
    }
    assets
}

async fn check_api(client: &reqwest::Client) -> Result<UpdateInfo, String> {
    let response = client
        .get(RELEASES_API)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Could not reach GitHub: {e}"))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err("No releases have been published yet.".to_string());
    }
    if !status.is_success() {
        if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        {
            return Err("GitHub's public release API is rate-limited right now.".to_string());
        }
        return Err(format!("GitHub returned HTTP {}.", status.as_u16()));
    }
    let mut releases: Vec<Release> = response
        .json()
        .await
        .map_err(|e| format!("Invalid GitHub release response: {e}"))?;
    let Some(index) = releases
        .iter()
        .position(|release| !release.draft && !release.prerelease)
    else {
        return Err("No releases have been published yet.".to_string());
    };
    let latest_release = releases.remove(index);
    let mut info = release_to_info(latest_release);
    if info.available && !info.forced {
        info.forced =
            forced_release_since(&releases, &info.current_version, &info.latest_version);
    }
    Ok(info)
}

fn xml_unescape(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

fn atom_entry_title(entry: &str) -> String {
    let Some(start) = entry.find("<title") else {
        return String::new();
    };
    let Some(open_end) = entry[start..].find('>') else {
        return String::new();
    };
    let content_start = start + open_end + 1;
    let Some(close) = entry[content_start..].find("</title>") else {
        return String::new();
    };
    xml_unescape(&entry[content_start..content_start + close])
}

/// Parse GitHub's releases Atom feed into release entries for the web
/// fallback. The feed carries the most recent releases (with their notes
/// as escaped HTML), which is enough to see whether a skipped release
/// between this build and the latest one was marked forced.
fn parse_releases_atom(xml: &str) -> Vec<Release> {
    let mut releases = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<entry") {
        let after = &rest[start..];
        let end = after
            .find("</entry>")
            .map(|index| index + "</entry>".len())
            .unwrap_or(after.len());
        let entry = &after[..end];
        rest = &after[end..];
        let tag = entry
            .split("/releases/tag/")
            .nth(1)
            .and_then(|tail| tail.split(['"', '\'', '<', '>', '?', '#', '/']).next())
            .map(str::trim)
            .unwrap_or("");
        if tag.is_empty() {
            continue;
        }
        releases.push(Release {
            tag_name: tag.to_string(),
            name: atom_entry_title(entry),
            body: xml_unescape(entry),
            draft: false,
            prerelease: false,
            forced_hint: false,
            published_at: String::new(),
            html_url: String::new(),
            assets: Vec::new(),
        });
    }
    releases
}

/// Fall back to GitHub's regular release pages (not the rate-limited REST
/// API) so update checks keep working when unauthenticated API requests are
/// throttled.
async fn check_web(client: &reqwest::Client) -> Result<UpdateInfo, String> {
    let response = client
        .get(RELEASES_LATEST_PAGE)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Could not reach GitHub: {e}"))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err("No releases have been published yet.".to_string());
    }
    if !status.is_success() {
        return Err(format!("GitHub returned HTTP {}.", status.as_u16()));
    }
    let release_url = response.url().to_string();
    let tag = parse_tag_from_release_url(&release_url).ok_or_else(|| {
        if response.url().path().trim_end_matches('/').ends_with("/releases") {
            "No releases have been published yet.".to_string()
        } else {
            "Could not determine the latest release tag from GitHub.".to_string()
        }
    })?;

    let page_html = response.text().await.unwrap_or_default();
    let page_lower = page_html.to_lowercase();
    let forced_hint = page_lower.contains("forced-update")
        || page_lower.contains("[forced]")
        || page_lower.contains("<!-- forced");

    let expanded_url = format!("https://github.com/{REPO}/releases/expanded_assets/{tag}");
    let mut assets = Vec::new();
    if let Ok(resp) = client
        .get(&expanded_url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(html) = resp.text().await {
                assets = parse_release_assets_html(&html, &tag);
            }
        }
    }

    let release = Release {
        tag_name: tag.clone(),
        name: String::new(),
        body: String::new(),
        draft: false,
        prerelease: false,
        forced_hint,
        published_at: String::new(),
        html_url: format!("https://github.com/{REPO}/releases/tag/{tag}"),
        assets,
    };
    let mut info = release_to_info(release);
    if info.available && !info.forced {
        if let Ok(resp) = client
            .get(RELEASES_ATOM)
            .timeout(Duration::from_secs(20))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(xml) = resp.text().await {
                    let releases = parse_releases_atom(&xml);
                    info.forced = forced_release_since(
                        &releases,
                        &info.current_version,
                        &info.latest_version,
                    );
                }
            }
        }
    }
    Ok(info)
}

/// Ask GitHub for the latest published release and compare it with this build.
pub async fn check(client: &reqwest::Client) -> Result<UpdateInfo, String> {
    match check_api(client).await {
        Ok(info) => Ok(info),
        Err(api_err) => match check_web(client).await {
            Ok(info) => Ok(info),
            Err(web_err) => {
                if api_err == "No releases have been published yet." {
                    Err(api_err)
                } else {
                    Err(format!("Could not check for updates: {web_err}"))
                }
            }
        },
    }
}

fn emit(app: &AppHandle, event: ProgressEvent) {
    let _ = app.emit("store-progress", event);
}

fn progress(
    app: &AppHandle,
    info: &UpdateInfo,
    stage: &str,
    downloaded: u64,
    total: Option<u64>,
    message: String,
) {
    emit(
        app,
        ProgressEvent {
            kind: "update".to_string(),
            game_id: None,
            version: Some(info.latest_version.clone()),
            stage: stage.to_string(),
            downloaded,
            total,
            message: Some(message),
        },
    );
}

const DOWNLOAD_MAX_ATTEMPTS: u32 = 3;

fn expected_total(
    asset_size: u64,
    content_length: Option<u64>,
    offset: u64,
    resumed: bool,
) -> Option<u64> {
    if asset_size > 0 {
        return Some(asset_size);
    }
    content_length.map(|len| if resumed { offset + len } else { len })
}

/// One download attempt starting at `offset` bytes already in the `.part`
/// file (0 = fresh). Resumes with a Range request when the server agrees
/// (206); otherwise restarts from scratch. Returns bytes now in the file.
async fn download_attempt(
    app: &AppHandle,
    client: &reqwest::Client,
    info: &UpdateInfo,
    url: &str,
    part: &Path,
    offset: u64,
) -> Result<u64, String> {
    let mut request = client.get(url);
    if offset > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
    }
    // No request timeout: reqwest's `.timeout()` covers the whole body
    // download, which aborts large files on slow connections mid-stream
    // ("error decoding response body"). Interruptions are handled by
    // resuming (below) instead.
    let response = request
        .send()
        .await
        .map_err(|e| format!("Could not download the update: {e}"))?;
    let status = response.status();
    if offset > 0 && status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        return Ok(offset);
    }
    let response = response
        .error_for_status()
        .map_err(|e| format!("Update download failed: {e}"))?;
    let resumed = offset > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
    let total = expected_total(
        info.asset_size,
        response.content_length(),
        offset,
        resumed,
    );

    let mut file = if resumed {
        tokio::fs::OpenOptions::new()
            .append(true)
            .open(part)
            .await
    } else {
        tokio::fs::File::create(part).await
    }
    .map_err(|e| format!("Could not create the update file: {e}"))?;
    let mut downloaded = if resumed { offset } else { 0 };
    let mut stream = response.bytes_stream();
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    progress(
        app,
        info,
        "downloading",
        downloaded,
        total,
        format!("Downloading WebGames Store {}", info.latest_version),
    );
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Update download interrupted: {e}"))?;
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Could not write the update: {e}"))?;
        downloaded += chunk.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(120) {
            progress(
                app,
                info,
                "downloading",
                downloaded,
                total,
                format!("Downloading WebGames Store {}", info.latest_version),
            );
            last_emit = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|e| format!("Could not finish the update download: {e}"))?;
    Ok(downloaded)
}

async fn download(
    app: &AppHandle,
    client: &reqwest::Client,
    info: &UpdateInfo,
) -> Result<PathBuf, String> {
    let url = info.asset_url.trim();
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("Invalid update URL: {e}"))?;
    if parsed.scheme() != "https"
        || !matches!(
            parsed.host_str(),
            Some("github.com" | "api.github.com" | "objects.githubusercontent.com")
        )
    {
        return Err("The update download URL is not a trusted GitHub URL.".to_string());
    }

    let dir = util::app_data_dir()?.join("updates");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Could not create the update folder: {e}"))?;
    let extension = Path::new(&info.asset_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_else(|| installer_extension());
    let file_name = format!("WebGames_Store_{}.{}", info.latest_version, extension);
    let part = dir.join(format!("{file_name}.part"));
    let final_path = dir.join(&file_name);

    // Resume from any partial download (e.g. an earlier interrupted
    // attempt), retrying a few times before giving up.
    let expected = (info.asset_size > 0).then_some(info.asset_size);
    let mut downloaded = tokio::fs::metadata(&part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if expected.map(|e| downloaded > e).unwrap_or(false) {
        // Partial is larger than the asset itself — corrupt, start over.
        let _ = tokio::fs::remove_file(&part).await;
        downloaded = 0;
    }
    let mut last_err = String::new();
    for attempt in 0..DOWNLOAD_MAX_ATTEMPTS {
        match download_attempt(app, client, info, url, &part, downloaded).await {
            Ok(size) => {
                downloaded = size;
                last_err.clear();
                break;
            }
            Err(err) => {
                last_err = err;
                downloaded = tokio::fs::metadata(&part)
                    .await
                    .map(|m| m.len())
                    .unwrap_or(downloaded);
                if attempt + 1 < DOWNLOAD_MAX_ATTEMPTS {
                    progress(
                        app,
                        info,
                        "downloading",
                        downloaded,
                        expected,
                        format!(
                            "Download interrupted — resuming ({})…",
                            attempted_size(downloaded, expected)
                        ),
                    );
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }
    if !last_err.is_empty() {
        return Err(last_err);
    }
    if let Some(expected) = expected {
        if downloaded != expected {
            return Err(format!(
                "Update download is incomplete ({downloaded} of {expected} bytes) and was discarded."
            ));
        }
    }
    let _ = tokio::fs::remove_file(&final_path).await;
    tokio::fs::rename(&part, &final_path)
        .await
        .map_err(|e| format!("Could not finalize the update download: {e}"))?;
    progress(
        app,
        info,
        "downloading",
        downloaded,
        expected,
        format!("Downloaded WebGames Store {}", info.latest_version),
    );
    Ok(final_path)
}

fn attempted_size(downloaded: u64, expected: Option<u64>) -> String {
    match expected {
        Some(total) => format!("{downloaded} of {total} bytes"),
        None => format!("{downloaded} bytes"),
    }
}

#[cfg(target_os = "linux")]
fn launch(app: &AppHandle, installer: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    std::fs::set_permissions(installer, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("Could not make the new AppImage executable: {e}"))?;
    let pid = std::process::id();
    // GTK registers this app under a single-instance application id, and KDE
    // runs desktop apps in a transient systemd service with ExitType=cgroup.
    // Starting the new AppImage while this process is still alive makes the
    // new instance forward activation to the old one and exit, while the old
    // instance panics on the duplicate `main` webview. Wait for this process
    // to exit (releasing its app id) before exec'ing the new AppImage. The
    // helper stays in the same cgroup, so systemd keeps it alive.
    let script = format!(
        "i=0; while kill -0 {pid} 2>/dev/null && [ \"$i\" -lt 150 ]; do i=$((i+1)); sleep 0.1; done; sleep 0.2; exec env -u APPIMAGE -u APPDIR -u ARGV0 -u LD_LIBRARY_PATH \"$1\""
    );
    Command::new("sh")
        .arg("-c")
        .arg(script)
        .arg("webgames-store-update")
        .arg(installer)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start the new AppImage: {e}"))?;
    app.exit(0);
    Ok(())
}

#[cfg(target_os = "windows")]
fn launch(app: &AppHandle, installer: &Path) -> Result<(), String> {
    use std::process::Command;

    let current = std::env::current_exe()
        .map_err(|e| format!("Could not determine the application executable: {e}"))?;
    let installer = installer.to_string_lossy().replace('\'', "''");
    let current = current.to_string_lossy().replace('\'', "''");
    // Let this app exit first, install silently, then start the new build.
    let script = format!(
        "Start-Sleep -Seconds 2; Start-Process -Wait -FilePath '{installer}' -ArgumentList '/S'; Start-Sleep -Seconds 2; Start-Process -FilePath '{current}'"
    );
    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script]);
    util::hide_console(&mut command);
    command
        .spawn()
        .map_err(|e| format!("Could not start the installer: {e}"))?;
    app.exit(0);
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn launch(_app: &AppHandle, _installer: &Path) -> Result<(), String> {
    Err("Updates are not supported on this platform.".to_string())
}

/// Download the newest release for this platform and hand off to it.
pub async fn install(app: &AppHandle, client: &reqwest::Client) -> Result<(), String> {
    let info = check(client).await?;
    if !info.available {
        return Err(format!(
            "WebGames Store {} is already up to date.",
            info.current_version
        ));
    }
    if info.asset_url.trim().is_empty() {
        return Err("This release has no installer for your platform.".to_string());
    }
    let installer = download(app, client, &info).await?;
    progress(
        app,
        &info,
        "installing",
        0,
        None,
        format!("Restarting into WebGames Store {}…", info.latest_version),
    );
    launch(app, &installer)
}

pub(crate) fn updates_dir() -> Result<std::path::PathBuf, String> {
    Ok(util::app_data_dir()?.join("updates"))
}

/// Remove stale downloaded installers so old update files do not pile up.
/// The AppImage this process is running from is never touched.
pub fn cleanup_updates() {
    let Ok(dir) = updates_dir() else {
        return;
    };
    let running = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if running.as_ref().map(|r| r == &path).unwrap_or(false) {
            continue;
        }
        if path.extension().map(|e| e == "part").unwrap_or(false) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| t.elapsed().map(|e| e.as_secs() > 86_400).unwrap_or(false))
            .unwrap_or(false);
        if stale {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_release_at_the_platform_installer() {
        let release: Release = serde_json::from_value(serde_json::json!({
            "tag_name": "v9.9.9",
            "body": "notes",
            "assets": [
                {"name": "source.tar.gz", "browser_download_url": "https://example.com/source.tar.gz", "size": 2},
                {"name": "WebGames_Store_9.9.9_amd64.AppImage", "browser_download_url": "https://example.com/app.AppImage", "size": 3},
                {"name": "WebGames_Store_9.9.9_x64-setup.exe", "browser_download_url": "https://example.com/setup.exe", "size": 4}
            ]
        }))
        .unwrap();
        let info = release_to_info(release);
        assert_eq!(info.latest_version, "9.9.9");
        assert!(info.available);
        if cfg!(target_os = "windows") {
            assert!(info.asset_name.ends_with(".exe"));
        } else if cfg!(target_os = "linux") {
            assert!(info.asset_name.ends_with(".AppImage"));
        }
    }

    #[test]
    fn expected_total_accounts_for_resumed_downloads() {
        // Asset size from the release metadata always wins.
        assert_eq!(expected_total(100, Some(90), 10, true), Some(100));
        assert_eq!(expected_total(100, None, 0, false), Some(100));
        // Without it, a resumed response only carries the remaining bytes.
        assert_eq!(expected_total(0, Some(90), 10, true), Some(100));
        assert_eq!(expected_total(0, Some(100), 0, false), Some(100));
        assert_eq!(expected_total(0, None, 10, true), None);
    }

    #[test]
    fn ignores_releases_that_are_not_newer() {
        let release: Release = serde_json::from_value(serde_json::json!({
            "tag_name": format!("v{}", current_version()),
        }))
        .unwrap();
        assert!(!release_to_info(release).available);
    }

    #[test]
    fn parses_tag_from_release_redirect_url() {
        assert_eq!(
            parse_tag_from_release_url(
                "https://github.com/HKHOP/webgames-store/releases/tag/v9.9.9"
            )
            .as_deref(),
            Some("v9.9.9")
        );
        assert_eq!(
            parse_tag_from_release_url("https://github.com/HKHOP/webgames-store/releases"),
            None
        );
    }

    #[test]
    fn parses_assets_from_release_page_html() {
        let html = r#"
            <a href="/HKHOP/webgames-store/releases/download/v9.9.9/WebGames.Store_9.9.9_amd64.AppImage">AppImage</a>
            <a href="/HKHOP/webgames-store/releases/download/v9.9.9/WebGames.Store_9.9.9_x64-setup.exe">Setup</a>
            <a href="/HKHOP/webgames-store/archive/refs/tags/v9.9.9.zip">Source</a>
        "#;
        let assets = parse_release_assets_html(html, "v9.9.9");
        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0].name, "WebGames.Store_9.9.9_amd64.AppImage");
        assert_eq!(
            assets[0].browser_download_url,
            "https://github.com/HKHOP/webgames-store/releases/download/v9.9.9/WebGames.Store_9.9.9_amd64.AppImage"
        );
        let picked = pick_asset(&assets).unwrap();
        if cfg!(target_os = "windows") {
            assert!(picked.name.ends_with(".exe"));
        } else if cfg!(target_os = "linux") {
            assert!(picked.name.ends_with(".AppImage"));
        }
    }

    #[test]
    fn skipped_forced_release_stays_forced_after_a_newer_normal_release() {
        let releases: Vec<Release> = serde_json::from_value(serde_json::json!([
            {"tag_name": "v0.1.24", "name": "Regular update", "body": "fixes"},
            {"tag_name": "v0.1.23", "name": "Forced update", "body": "<!-- forced-update -->"}
        ]))
        .unwrap();
        // On 0.1.22, updating to 0.1.24 still crosses forced 0.1.23.
        assert!(forced_release_since(&releases, "0.1.22", "0.1.24"));
        // Already on 0.1.23: the forced release is not newer than current.
        assert!(!forced_release_since(&releases, "0.1.23", "0.1.24"));
        // Already past it.
        assert!(!forced_release_since(&releases, "0.1.24", "0.1.24"));
        // Prereleases and drafts never force an update.
        let ignored: Vec<Release> = serde_json::from_value(serde_json::json!([
            {"tag_name": "v0.1.25", "prerelease": true, "body": "[forced]"},
            {"tag_name": "v0.1.24", "draft": true, "body": "[forced]"}
        ]))
        .unwrap();
        assert!(!forced_release_since(&ignored, "0.1.22", "0.1.24"));
    }

    #[test]
    fn parses_forced_release_from_atom_feed() {
        let xml = r#"<feed>
            <entry>
                <title>Regular update</title>
                <link rel="alternate" href="https://github.com/HKHOP/webgames-store/releases/tag/v0.1.24"/>
                <content type="html">&lt;p&gt;Bug fixes&lt;/p&gt;</content>
            </entry>
            <entry>
                <title>Important update</title>
                <link rel="alternate" href="https://github.com/HKHOP/webgames-store/releases/tag/v0.1.23"/>
                <content type="html">&lt;!-- forced-update --&gt;</content>
            </entry>
        </feed>"#;
        let releases = parse_releases_atom(xml);
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].tag_name, "v0.1.24");
        assert!(!release_forced(&releases[0]));
        assert!(release_forced(&releases[1]));
        assert!(forced_release_since(&releases, "0.1.22", "0.1.24"));
    }
}
