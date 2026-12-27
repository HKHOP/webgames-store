use crate::catalog::GameEntry;
use crate::util;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstalledGame {
    #[serde(flatten)]
    pub entry: GameEntry,
    pub folder: String,
    pub runtime_version: String,
    pub installed_at: u64,
    #[serde(default)]
    pub last_launched_at: Option<u64>,
    /// Derived from the game's `assets-prefetched.json` marker at load
    /// time (never trusted from the saved record).
    #[serde(default)]
    pub assets_prefetched: bool,
}

pub fn installed_games() -> Result<Vec<InstalledGame>, String> {
    let dir = util::games_dir()?;
    let mut games = Vec::new();
    let entries = fs::read_dir(&dir).map_err(|e| format!("Could not read games directory: {e}"))?;
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let meta_path = entry.path().join("game.json");
        let Ok(text) = fs::read_to_string(&meta_path) else {
            continue;
        };
        if let Ok(mut game) = serde_json::from_str::<InstalledGame>(&text) {
            game.assets_prefetched =
                crate::asset_prefetch::is_prefetched(&entry.path(), &game.entry.url);
            games.push(game);
        }
    }
    games.sort_by(|a, b| {
        a.entry
            .name
            .to_lowercase()
            .cmp(&b.entry.name.to_lowercase())
    });
    Ok(games)
}

pub fn find_installed(id: &str) -> Result<Option<InstalledGame>, String> {
    Ok(installed_games()?.into_iter().find(|g| g.entry.id == id))
}

pub fn game_dir(game: &InstalledGame) -> Result<PathBuf, String> {
    Ok(util::games_dir()?.join(&game.folder))
}

/// Refresh the catalog-owned fields of an installed game while preserving its
/// folder, runtime, and timestamps. Returns true when something changed.
pub fn apply_catalog_entry(game: &mut InstalledGame, entry: &GameEntry) -> bool {
    if game.entry == *entry {
        return false;
    }
    game.entry = entry.clone();
    true
}

/// Keep installed game metadata in sync with the latest catalog so new launcher
/// options (embed flags, URLs, etc.) apply without reinstalling.
pub fn sync_installed_with_catalog(entries: &[GameEntry]) -> Result<usize, String> {
    let mut updated = 0;
    for mut game in installed_games()? {
        if let Some(entry) = entries.iter().find(|e| e.id == game.entry.id) {
            if apply_catalog_entry(&mut game, entry) {
                save_installed(&game)?;
                updated += 1;
            }
        }
    }
    Ok(updated)
}

pub fn save_installed(game: &InstalledGame) -> Result<(), String> {
    let dir = game_dir(game)?;
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create game folder: {e}"))?;
    let data = serde_json::to_vec_pretty(game).map_err(|e| e.to_string())?;
    fs::write(dir.join("game.json"), data).map_err(|e| format!("Could not save game metadata: {e}"))
}

pub fn unique_folder_for(entry: &GameEntry) -> Result<String, String> {
    let games = util::games_dir()?;
    let base = util::sanitize_filename(&entry.name);
    let mut candidate = base.clone();
    let mut index = 2u32;
    loop {
        let path = games.join(&candidate);
        if !path.exists() {
            return Ok(candidate);
        }
        let meta_path = path.join("game.json");
        if let Ok(text) = fs::read_to_string(&meta_path) {
            if let Ok(existing) = serde_json::from_str::<InstalledGame>(&text) {
                if existing.entry.id == entry.id {
                    return Ok(candidate);
                }
            }
        }
        candidate = format!("{base}-{index}");
        index += 1;
    }
}

fn extension_from_url(url: &str) -> Option<String> {
    let no_fragment = url.split(['?', '#']).next().unwrap_or(url);
    let file = no_fragment.rsplit('/').next().unwrap_or(no_fragment);
    let ext = file.rsplit('.').next()?.to_lowercase();
    match ext.as_str() {
        "png" | "svg" | "jpg" | "jpeg" | "webp" | "ico" | "gif" => Some(ext),
        _ => None,
    }
}

fn sniff_extension(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "jpg"
    } else if bytes.starts_with(b"\x00\x00\x01\x00") {
        "ico"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else {
        "png"
    }
}

pub fn find_saved_icon(game_dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(game_dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("icon.") && entry.path().is_file() {
            return Some(entry.path());
        }
    }
    None
}

/// Center-crop a non-square image into a square PNG. Launcher icons are shown
/// square, and wide cover art otherwise appears tiny or stretched.
fn square_icon(bytes: &[u8], extension: &str) -> Option<(Vec<u8>, &'static str)> {
    if !matches!(extension, "png" | "jpg" | "jpeg" | "webp") {
        return None;
    }
    use image::GenericImageView;
    let image = image::load_from_memory(bytes).ok()?;
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 || width == height {
        return None;
    }
    let size = width.min(height);
    let cropped = image.crop_imm((width - size) / 2, (height - size) / 2, size, size);
    let mut png = Vec::new();
    cropped
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some((png, "png"))
}

pub async fn download_icon(
    client: &reqwest::Client,
    entry: &GameEntry,
    game_dir: &Path,
) -> Result<PathBuf, String> {
    let icon_url = if entry.app_icon.trim().is_empty() {
        entry.icon.trim()
    } else {
        entry.app_icon.trim()
    };
    if icon_url.is_empty() {
        return Err("No game icon URL is available".to_string());
    }
    let response = client
        .get(icon_url)
        .timeout(std::time::Duration::from_secs(25))
        .send()
        .await
        .map_err(|e| format!("Could not download game icon: {e}"))?;
    let response = response
        .error_for_status()
        .map_err(|e| format!("Game icon download failed: {e}"))?;
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("Could not read game icon: {e}"))?;
    if bytes.is_empty() || bytes.len() > 8 * 1024 * 1024 {
        return Err("Game icon is empty or too large".to_string());
    }
    let mut extension =
        extension_from_url(icon_url).unwrap_or_else(|| sniff_extension(&bytes).to_string());
    let mut bytes = bytes.to_vec();
    if let Some((squared, squared_extension)) = square_icon(&bytes, &extension) {
        bytes = squared;
        extension = squared_extension.to_string();
    }
    // Replace any older icon so the shortcut never points at stale artwork.
    if let Ok(entries) = fs::read_dir(game_dir) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("icon.") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let path = game_dir.join(format!("icon.{extension}"));
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|e| format!("Could not save game icon: {e}"))?;
    #[cfg(target_os = "windows")]
    if extension == "png" {
        if let Some(ico) = write_png_as_ico(&path, &bytes) {
            return Ok(ico);
        }
    }
    Ok(path)
}

/// Wrap a PNG in an ICO container. Windows shortcut icon locations can only
/// point at ICO/EXE/DLL resources, and ICO files may embed PNG data directly.
#[cfg(target_os = "windows")]
fn write_png_as_ico(png_path: &Path, png: &[u8]) -> Option<PathBuf> {
    use image::GenericImageView;
    let image = image::load_from_memory(png).ok()?;
    let (mut width, mut height) = image.dimensions();
    let png = if width > 256 || height > 256 {
        let resized = image.resize(256, 256, image::imageops::FilterType::Lanczos3);
        width = resized.width();
        height = resized.height();
        let mut out = Vec::new();
        resized
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .ok()?;
        out
    } else {
        png.to_vec()
    };
    let size = u32::try_from(png.len()).ok()?;
    let mut ico = Vec::with_capacity(22 + png.len());
    ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
    ico.push(if width == 256 { 0 } else { width as u8 });
    ico.push(if height == 256 { 0 } else { height as u8 });
    ico.extend_from_slice(&[0, 0, 1, 0, 32, 0]);
    ico.extend_from_slice(&size.to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(&png);
    let path = png_path.with_extension("ico");
    fs::write(&path, ico).ok()?;
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squares_non_square_icons_but_keeps_square_ones() {
        let wide = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            8,
            4,
            image::Rgba([10, 20, 30, 255]),
        ));
        let mut png = Vec::new();
        wide.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (squared, extension) = square_icon(&png, "png").unwrap();
        assert_eq!(extension, "png");
        let squared = image::load_from_memory(&squared).unwrap();
        assert_eq!((squared.width(), squared.height()), (4, 4));

        let square = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([1, 2, 3, 255]),
        ));
        let mut png = Vec::new();
        square
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(square_icon(&png, "png").is_none());
    }

    #[test]
    fn applying_catalog_entry_updates_entry_but_keeps_install_fields() {
        let entry = GameEntry {
            id: "gta-5".to_string(),
            name: "Grand Theft Auto V".to_string(),
            description: String::new(),
            authors: Vec::new(),
            url: "https://example.com/game".to_string(),
            icon: String::new(),
            app_icon: String::new(),
            preview: String::new(),
            block_ads: true,
            embed: true,
            embed_sandbox: String::new(),
            embed_allow: String::new(),
            embed_referrer_policy: String::new(),
            embed_ignore_x_frame: false,
            focus_iframe: false,
            extensions: Vec::new(),
            prefetch_assets: false,
        };
        let mut game = InstalledGame {
            entry: entry.clone(),
            folder: "Grand Theft Auto V".to_string(),
            runtime_version: "1.0".to_string(),
            installed_at: 42,
            last_launched_at: Some(99),
            assets_prefetched: false,
        };
        assert!(!apply_catalog_entry(&mut game, &entry));

        let mut updated = entry;
        updated.embed_ignore_x_frame = true;
        assert!(apply_catalog_entry(&mut game, &updated));
        assert!(game.entry.embed_ignore_x_frame);
        assert_eq!(game.folder, "Grand Theft Auto V");
        assert_eq!(game.runtime_version, "1.0");
        assert_eq!(game.installed_at, 42);
        assert_eq!(game.last_launched_at, Some(99));
    }
}
