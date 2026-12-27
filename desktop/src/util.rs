use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Serialize)]
pub struct ProgressEvent {
    pub kind: String,
    pub game_id: Option<String>,
    pub version: Option<String>,
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub message: Option<String>,
}

/// Android does not set HOME/XDG for apps, so the data directory comes from the
/// Tauri path resolver (set once at startup).
#[cfg(target_os = "android")]
static ANDROID_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
pub fn set_android_data_dir(dir: PathBuf) {
    let _ = ANDROID_DATA_DIR.set(dir);
}

pub fn app_data_dir() -> Result<PathBuf, String> {
    #[cfg(target_os = "android")]
    if let Some(dir) = ANDROID_DATA_DIR.get() {
        fs::create_dir_all(dir).map_err(|e| format!("Could not create data directory: {e}"))?;
        return Ok(dir.clone());
    }
    let base = dirs::data_local_dir()
        .ok_or_else(|| "Could not determine the local application data directory".to_string())?;
    let folder = if cfg!(target_os = "windows") {
        "WebGamesStore"
    } else {
        "webgames-store"
    };
    let dir = base.join(folder);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create data directory: {e}"))?;
    Ok(dir)
}

pub fn games_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("games");
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create games directory: {e}"))?;
    Ok(dir)
}

pub fn runtime_cache_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("runtime");
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create runtime directory: {e}"))?;
    Ok(dir)
}

pub fn catalog_cache_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("catalog-cache.json"))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppSettings {
    /// Use the discrete GPU for rendering on hybrid-graphics machines.
    /// On by default; only presented in the UI on hybrid systems.
    #[serde(default = "default_dedicated_graphics")]
    pub dedicated_graphics: bool,
    /// Open games immediately without first running their background asset
    /// pre-download (see `asset_prefetch`). Off by default: flagged games
    /// pre-download once after install, and a launch waits for a pending
    /// pre-download to finish first.
    #[serde(default)]
    pub play_without_asset_download: bool,
}

fn default_dedicated_graphics() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            dedicated_graphics: true,
            play_without_asset_download: false,
        }
    }
}

pub fn settings_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("settings.json"))
}

pub fn load_settings() -> AppSettings {
    let Ok(path) = settings_path() else {
        return AppSettings::default();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return AppSettings::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_settings(settings: &AppSettings) -> Result<(), String> {
    let path = settings_path()?;
    let data = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(&path, data).map_err(|e| format!("Could not save settings: {e}"))
}

pub fn catalog_sources_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("catalog-sources.json"))
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn sanitize_filename(input: &str) -> String {
    let mut out = String::new();
    for c in input.chars() {
        if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    let mut s = out.split_whitespace().collect::<Vec<_>>().join(" ");
    s = s.trim_matches(|c: char| c == '.' || c == ' ').to_string();
    if s.is_empty() {
        s = "game".to_string();
    }
    if s.chars().count() > 80 {
        s = s.chars().take(80).collect::<String>();
        s = s
            .trim_end_matches(|c: char| c == '.' || c == ' ')
            .to_string();
    }
    if s.is_empty() {
        s = "game".to_string();
    }
    s
}

pub fn embed_port(id: &str) -> u16 {
    // Deterministic FNV-1a hash into the dynamic port range so embed games get
    // a stable localhost URL across launches.
    let mut hash: u32 = 0x811c_9dc5;
    for byte in id.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    49152 + (hash % 10000) as u16
}

pub fn embed_url_for_port(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}

#[cfg(target_os = "linux")]
pub fn game_launch_url(entry: &crate::catalog::GameEntry) -> String {
    if entry.embed {
        embed_url_for_port(embed_port(&entry.id))
    } else {
        entry.url.clone()
    }
}

/// The desktop entry id (and Wayland app id) Chrome gives a `--app=` window.
///
/// Chrome builds the app name from the URL host and path, then the desktop
/// filename as `chrome-<app name>-<profile folder>.desktop`. Because each game
/// runs with its own `--user-data-dir` and the default profile folder, the id is
/// deterministic. Naming our game shortcut `<id>.desktop` lets KDE associate
/// the window with the game's favicon.
#[cfg(target_os = "linux")]
pub fn wayland_app_id(url: &str) -> String {
    let parsed = reqwest::Url::parse(url).ok();
    let (host, path) = match parsed {
        Some(parsed) => (
            parsed.host_str().unwrap_or_default().to_string(),
            parsed.path().to_string(),
        ),
        None => (url.to_string(), String::new()),
    };
    let app_name = format!("{host}_{path}");
    format!("chrome-{}-Default", sanitize_chrome_app_name(&app_name))
}

/// Mirrors Chromium's filename sanitizing for web app desktop entries:
/// characters illegal in a filename become `_`, and spaces become `_`.
#[cfg(target_os = "linux")]
fn sanitize_chrome_app_name(input: &str) -> String {
    input
        .chars()
        .map(|c| {
            if c == ' '
                || c.is_control()
                || matches!(c, '*' | '/' | ':' | '<' | '>' | '?' | '\\' | '|' | '"')
            {
                '_'
            } else {
                c
            }
        })
        .collect()
}

pub fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            total += dir_size(&p);
        } else if meta.is_file() {
            total += meta.len();
        }
    }
    total
}

#[cfg(target_os = "windows")]
pub fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

pub fn log_launch_error(game_id: &str, message: &str) {
    let Ok(dir) = app_data_dir().map(|d| d.join("logs")) else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let line = format!(
        "[{}] launch '{}' failed: {}\n",
        now_unix(),
        game_id,
        message
    );
    let path = dir.join("launcher.log");
    if let Ok(mut existing) = fs::read_to_string(&path) {
        if existing.len() > 64 * 1024 {
            existing = existing[existing.len() - 32 * 1024..].to_string();
        }
        existing.push_str(&line);
        let _ = fs::write(&path, existing);
    } else {
        let _ = fs::write(&path, line);
    }
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(20))
        .user_agent("WebGamesStore/0.1")
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn wayland_app_id_matches_chromes_web_app_desktop_name() {
        assert_eq!(
            wayland_app_id("https://play2048.co/"),
            "chrome-play2048.co__-Default"
        );
        assert_eq!(
            wayland_app_id("https://hexgl.bkcore.com/play/"),
            "chrome-hexgl.bkcore.com__play_-Default"
        );
    }
}
