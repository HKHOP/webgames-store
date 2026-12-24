use crate::util;
use serde::Deserialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const ARCHIVE_NAME: &str = "ublock-origin-lite.zip";
const EXTENSION_DIR_NAME: &str = "ublock-origin-lite";

#[derive(Deserialize)]
struct ExtensionManifest {
    version: String,
}

fn bundled_archive() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let direct = exe_dir.join("resources").join(ARCHIVE_NAME);
    if direct.is_file() {
        return Some(direct);
    }

    #[cfg(target_os = "linux")]
    {
        // Tauri's Linux AppImage bundler places resources under productName
        // ("WebGames Store"), while some packages use the binary name.
        for dir_name in ["WebGames Store", "webgames-store"] {
            let lib_path = exe_dir
                .join("../lib")
                .join(dir_name)
                .join("resources")
                .join(ARCHIVE_NAME);
            if lib_path.is_file() {
                return Some(lib_path);
            }
            if let Some(appdir) = std::env::var_os("APPDIR") {
                let appdir_path = PathBuf::from(appdir)
                    .join("usr/lib")
                    .join(dir_name)
                    .join("resources")
                    .join(ARCHIVE_NAME);
                if appdir_path.is_file() {
                    return Some(appdir_path);
                }
            }
        }
    }

    None
}

fn manifest_version_from_archive(archive_path: &Path) -> Result<String, String> {
    let file = fs::File::open(archive_path)
        .map_err(|e| format!("Could not open the bundled ad blocker: {e}"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("The bundled ad blocker archive is invalid: {e}"))?;
    let manifest = archive
        .by_name("manifest.json")
        .map_err(|e| format!("The bundled ad blocker has no manifest: {e}"))?;
    let manifest: ExtensionManifest = serde_json::from_reader(manifest)
        .map_err(|e| format!("The bundled ad blocker manifest is invalid: {e}"))?;
    Ok(manifest.version)
}

fn installed_version(extension_dir: &Path) -> Option<String> {
    let text = fs::read_to_string(extension_dir.join("manifest.json")).ok()?;
    serde_json::from_str::<ExtensionManifest>(&text)
        .ok()
        .map(|manifest| manifest.version)
}

fn extract_archive(archive_path: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        fs::remove_dir_all(destination)
            .map_err(|e| format!("Could not replace the old ad blocker files: {e}"))?;
    }
    fs::create_dir_all(destination)
        .map_err(|e| format!("Could not create the ad blocker folder: {e}"))?;

    let file = fs::File::open(archive_path)
        .map_err(|e| format!("Could not open the bundled ad blocker: {e}"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("The bundled ad blocker archive is invalid: {e}"))?;

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|e| format!("Could not read the bundled ad blocker: {e}"))?;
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
        return Err("The bundled ad blocker did not contain its manifest.".to_string());
    }
    Ok(())
}

/// Ensure the bundled uBlock Origin Lite extension is available in app data.
/// Its filter lists update together with the app's bundled extension version.
pub fn ensure_installed() -> Result<Option<PathBuf>, String> {
    let Some(archive_path) = bundled_archive() else {
        return Ok(None);
    };
    let version = manifest_version_from_archive(&archive_path)?;
    let extension_dir = util::app_data_dir()?
        .join("extensions")
        .join(EXTENSION_DIR_NAME);
    if installed_version(&extension_dir).as_deref() == Some(version.as_str()) {
        return Ok(Some(extension_dir));
    }

    extract_archive(&archive_path, &extension_dir)?;
    Ok(Some(extension_dir))
}
