#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use crate::extension_fetch::{
    download_extension, emit_progress, marker_matches, resolve_spec, write_marker, ExtensionSpec,
};
use crate::util;
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use tauri::AppHandle;

const EXTENSION_DIR_NAME: &str = "ignore-x-frame-options";
const RULES_FILE: &str = "webgames-rules.json";
const MAX_CRX_BYTES: u64 = 5 * 1024 * 1024;
const EXPECTED_VERSION: &str = "1";

/// Pinned fallback for the Ignore X-Frame-Options CRX hosted in this
/// repository's `extensions/` folder. The hosted `versions.json` overrides
/// this when a newer build is published there.
pub fn spec() -> ExtensionSpec {
    ExtensionSpec {
        slug: EXTENSION_DIR_NAME,
        title: "Ignore X-Frame-Options",
        version: EXPECTED_VERSION.to_string(),
        file_name: "ignore-x-frame-options.crx".to_string(),
        url: "https://raw.githubusercontent.com/HKHOP/webgames-store/main/extensions/ignore-x-frame-options.crx"
            .to_string(),
        sha256: "0f912f4b323afa3014c47be3b575319430fd180a5c60af89430b3aa1c7676d76".to_string(),
        max_bytes: MAX_CRX_BYTES,
    }
}

fn extension_dir() -> Result<PathBuf, String> {
    Ok(util::app_data_dir()?
        .join("extensions")
        .join(EXTENSION_DIR_NAME))
}

fn extension_installed(extension_dir: &Path) -> bool {
    extension_dir.join("manifest.json").is_file()
        && extension_dir.join("background.js").is_file()
        && extension_dir.join(RULES_FILE).is_file()
}

fn extracted_extension_present(extension_dir: &Path) -> bool {
    extension_dir.join("manifest.json").is_file() && extension_dir.join("background.js").is_file()
}

/// Add static response-header rules to the downloaded extension. The Web Store
/// extension strips X-Frame-Options and CSP from its service worker, but the
/// local wrapper also uses COOP/COEP, so cross-origin game frames must opt into
/// COEP and allow cross-origin embedding. Static rules also avoid a startup
/// race where the wrapper frame loads before the extension's session rule is
/// registered.
fn augment_extension(destination: &Path) -> Result<(), String> {
    let manifest_path = destination.join("manifest.json");
    let manifest_text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("Could not read the extension manifest: {e}"))?;
    let mut manifest: serde_json::Value = serde_json::from_str(&manifest_text)
        .map_err(|e| format!("The extension manifest is invalid: {e}"))?;
    let object = manifest
        .as_object_mut()
        .ok_or_else(|| "The extension manifest is not a JSON object.".to_string())?;

    let rules = serde_json::json!([
        {
            "id": 1,
            "priority": 1,
            "action": {
                "type": "modifyHeaders",
                "responseHeaders": [
                    { "header": "x-frame-options", "operation": "remove" },
                    { "header": "content-security-policy", "operation": "remove" },
                    { "header": "cross-origin-resource-policy", "operation": "set", "value": "cross-origin" },
                    { "header": "cross-origin-embedder-policy", "operation": "set", "value": "credentialless" }
                ]
            },
            "condition": {
                "urlFilter": "*",
                "resourceTypes": ["sub_frame"]
            }
        }
    ]);
    let rules_bytes = serde_json::to_vec_pretty(&rules).map_err(|e| e.to_string())?;
    fs::write(destination.join(RULES_FILE), rules_bytes)
        .map_err(|e| format!("Could not write the extension header rules: {e}"))?;

    let dnr = object
        .entry("declarative_net_request")
        .or_insert_with(|| serde_json::json!({ "rule_resources": [] }));
    let resources = dnr
        .as_object_mut()
        .and_then(|value| value.get_mut("rule_resources"))
        .and_then(|value| value.as_array_mut())
        .ok_or_else(|| {
            "The extension has an invalid declarative_net_request section.".to_string()
        })?;
    if !resources
        .iter()
        .any(|resource| resource.get("path").and_then(|path| path.as_str()) == Some(RULES_FILE))
    {
        resources.push(serde_json::json!({
            "id": "webgames_embed_headers",
            "enabled": true,
            "path": RULES_FILE
        }));
    }
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(&manifest_path, manifest_bytes)
        .map_err(|e| format!("Could not update the extension manifest: {e}"))?;
    Ok(())
}

/// Return the byte offset where the ZIP payload starts in a CRX file (or 0 for
/// a plain ZIP).
pub(crate) fn crx_zip_offset(bytes: &[u8]) -> Result<usize, String> {
    if bytes.starts_with(b"PK\x03\x04") {
        return Ok(0);
    }
    if !bytes.starts_with(b"Cr24") || bytes.len() < 12 {
        return Err("The downloaded file is not a valid extension archive.".to_string());
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let offset = match version {
        3 => {
            let header_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as u64;
            12u64
                .checked_add(header_len)
                .ok_or_else(|| "The extension archive header is invalid.".to_string())?
        }
        2 => {
            if bytes.len() < 16 {
                return Err("The extension archive header is truncated.".to_string());
            }
            let public_key_len =
                u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as u64;
            let signature_len =
                u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as u64;
            16u64
                .checked_add(public_key_len)
                .and_then(|value| value.checked_add(signature_len))
                .ok_or_else(|| "The extension archive header is invalid.".to_string())?
        }
        _ => return Err("Unsupported extension archive version.".to_string()),
    };
    if offset >= bytes.len() as u64 {
        return Err("The extension archive is truncated.".to_string());
    }
    Ok(offset as usize)
}

fn extract_zip(zip_bytes: &[u8], destination: &Path) -> Result<(), String> {
    if destination.exists() {
        fs::remove_dir_all(destination)
            .map_err(|e| format!("Could not replace the old extension files: {e}"))?;
    }
    fs::create_dir_all(destination)
        .map_err(|e| format!("Could not create the extension folder: {e}"))?;

    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("The downloaded extension archive is invalid: {e}"))?;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|e| format!("Could not read the extension archive: {e}"))?;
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
        let output_path = destination.join(relative_path);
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

    if !extracted_extension_present(destination) {
        return Err(
            "The downloaded extension did not contain its manifest and background script."
                .to_string(),
        );
    }
    Ok(())
}

/// The already-downloaded Ignore X-Frame-Options folder, if unpacked in app
/// data. Launch paths only use the cache; downloads and update checks
/// happen during install / runtime update.
pub fn cached_extension() -> Option<PathBuf> {
    let dir = extension_dir().ok()?;
    extension_installed(&dir).then_some(dir)
}

#[derive(serde::Deserialize)]
struct ExtensionManifest {
    version: Option<String>,
}

fn installed_version(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join("manifest.json")).ok()?;
    let manifest = serde_json::from_str::<ExtensionManifest>(&text).ok()?;
    manifest.version.filter(|v| !v.trim().is_empty())
}

/// Store-extension update detection: returns the installed version and the
/// resolved spec when the downloaded copy is missing or differs from the
/// build the hosted `versions.json` (or the pinned fallback) resolves to.
/// Legacy marker-less installs count as up to date while the hosted
/// manifest is unreachable, mirroring `ensure_downloaded`.
pub async fn pending_update(client: &reqwest::Client) -> Option<(Option<String>, ExtensionSpec)> {
    let dir = extension_dir().ok()?;
    let (spec, from_remote) = resolve_spec(client, spec()).await;
    let up_to_date = extension_installed(&dir)
        && (marker_matches(spec.slug, &spec.version, &spec.sha256) || !from_remote);
    (!up_to_date).then_some((installed_version(&dir), spec))
}

/// Download the latest Ignore X-Frame-Options CRX from this repository and
/// unpack (+ augment) it into app data, reporting progress as a tracked
/// download. Re-downloads whenever the hosted version/checksum differs
/// from the installed copy's marker.
pub async fn ensure_downloaded(
    app: Option<&AppHandle>,
    client: &reqwest::Client,
    game_id: Option<&str>,
) -> Result<PathBuf, String> {
    let dir = extension_dir()?;
    let (spec, from_remote) = resolve_spec(client, spec()).await;
    if extension_installed(&dir) {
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
            "Extracting Ignore X-Frame-Options…",
        );
        let bytes = fs::read(&archive)
            .map_err(|e| format!("Could not read the downloaded extension: {e}"))?;
        if bytes.len() as u64 > MAX_CRX_BYTES {
            return Err("The downloaded extension archive is unexpectedly large.".to_string());
        }
        let offset = crx_zip_offset(&bytes)?;
        extract_zip(&bytes[offset..], &dir)?;
        augment_extension(&dir)?;
        write_marker(spec.slug, &spec.version, &spec.sha256)?;
        emit_progress(
            app,
            &spec,
            game_id,
            "done",
            0,
            None,
            "Ignore X-Frame-Options ready",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_crx3_zip_offset() {
        let mut bytes = vec![b'C', b'r', b'2', b'4'];
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(&[0; 5]);
        bytes.extend_from_slice(b"PK\x03\x04payload");
        assert_eq!(crx_zip_offset(&bytes).unwrap(), 17);
    }

    #[test]
    fn reads_crx2_zip_offset() {
        let mut bytes = vec![b'C', b'r', b'2', b'4'];
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&[0; 7]);
        bytes.extend_from_slice(b"PK\x03\x04payload");
        assert_eq!(crx_zip_offset(&bytes).unwrap(), 23);
    }

    #[test]
    fn rejects_invalid_extension_archives() {
        assert!(crx_zip_offset(b"not an archive").is_err());
        let mut bytes = vec![b'C', b'r', b'2', b'4'];
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(&999u32.to_le_bytes());
        assert!(crx_zip_offset(&bytes).is_err());
    }

    #[test]
    #[ignore = "downloads the repository-hosted extension"]
    fn downloads_and_augments_store_extension() {
        let client = crate::util::http_client();
        let dir = tauri::async_runtime::block_on(ensure_downloaded(None, &client, None)).unwrap();
        assert!(extension_installed(&dir));
        let manifest: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["manifest_version"], 3);
        assert_eq!(manifest["name"], "ignore-x-frame-options");
        assert_eq!(
            manifest["declarative_net_request"]["rule_resources"][0]["path"],
            RULES_FILE
        );
        let rules: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join(RULES_FILE)).unwrap()).unwrap();
        let headers = rules[0]["action"]["responseHeaders"].as_array().unwrap();
        let header = |name: &str| {
            headers
                .iter()
                .find(|h| h["header"] == name)
                .cloned()
                .unwrap()
        };
        assert_eq!(header("x-frame-options")["operation"], "remove");
        assert_eq!(header("content-security-policy")["operation"], "remove");
        assert_eq!(
            header("cross-origin-resource-policy")["value"],
            "cross-origin"
        );
        assert_eq!(
            header("cross-origin-embedder-policy")["value"],
            "credentialless"
        );
    }

    #[test]
    fn augments_extension_with_static_embed_header_rules() {
        let temp = std::env::temp_dir().join(format!(
            "wgs-xframe-augment-test-{}-{}",
            std::process::id(),
            util::now_unix()
        ));
        fs::create_dir_all(&temp).unwrap();
        fs::write(
            temp.join("manifest.json"),
            r#"{"manifest_version":3,"name":"Test","version":"1","permissions":["declarativeNetRequest"]}"#,
        )
        .unwrap();
        fs::write(temp.join("background.js"), "").unwrap();

        augment_extension(&temp).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(temp.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(
            manifest["declarative_net_request"]["rule_resources"][0]["path"],
            RULES_FILE
        );
        let rules: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(temp.join(RULES_FILE)).unwrap()).unwrap();
        let headers = rules[0]["action"]["responseHeaders"].as_array().unwrap();
        let header = |name: &str| {
            headers
                .iter()
                .find(|h| h["header"] == name)
                .cloned()
                .unwrap()
        };
        assert_eq!(header("x-frame-options")["operation"], "remove");
        assert_eq!(header("content-security-policy")["operation"], "remove");
        assert_eq!(
            header("cross-origin-embedder-policy")["value"],
            "credentialless"
        );
        assert_eq!(
            header("cross-origin-resource-policy")["value"],
            "cross-origin"
        );
        assert!(extension_installed(&temp));
        let _ = fs::remove_dir_all(&temp);
    }
}
