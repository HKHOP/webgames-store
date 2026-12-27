#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use crate::catalog::GameEntry;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

/// Public Discord application (client) ID for WebGames Store Rich Presence.
pub const APPLICATION_ID: &str = "1585703687714504888";

#[cfg(unix)]
type IpcStream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type IpcStream = std::fs::File;

pub struct DiscordPresence {
    stream: IpcStream,
    pid: u32,
    cleared: bool,
    started_at_unix: u64,
}

fn next_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("webgames-store-{nanos}")
}

fn discord_artwork_supported(url: &str) -> bool {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    !path.ends_with(".ico") && !path.ends_with(".svg")
}

/// Pick the best public artwork URL for Discord's large activity image.
/// Catalog `icon` is a manual override and square, so prefer it; otherwise
/// use the higher-resolution preview card before falling back to a tiny
/// site favicon. Skip `.ico` and `.svg` files because Discord's external
/// image proxy rejects them.
pub fn artwork_url(entry: &GameEntry) -> &str {
    [&entry.icon, &entry.preview, &entry.app_icon]
        .into_iter()
        .map(|url| url.trim())
        .find(|url| !url.is_empty() && discord_artwork_supported(url))
        .unwrap_or("")
}

pub fn activity_payload(entry: &GameEntry, started_at_unix: u64, title: Option<&str>) -> Value {
    let mut activity = json!({
        "name": entry.name,
        "details": entry.name,
        "timestamps": { "start": started_at_unix * 1000 },
        "type": 0,
    });
    if let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) {
        if title != entry.name {
            activity["state"] = json!(title);
        }
    }
    let artwork = artwork_url(entry);
    if !artwork.is_empty() {
        activity["assets"] = json!({
            "large_image": artwork,
            "large_text": entry.name,
        });
    }
    activity
}

fn write_frame<W: Write>(writer: &mut W, opcode: u32, payload: &Value) -> Result<(), String> {
    let data = serde_json::to_vec(payload)
        .map_err(|e| format!("Could not encode Discord RPC message: {e}"))?;
    let length = u32::try_from(data.len())
        .map_err(|_| "Discord RPC message is too large".to_string())?;
    let mut header = [0u8; 8];
    header[..4].copy_from_slice(&opcode.to_le_bytes());
    header[4..].copy_from_slice(&length.to_le_bytes());
    writer
        .write_all(&header)
        .map_err(|e| format!("Could not write to Discord: {e}"))?;
    writer
        .write_all(&data)
        .map_err(|e| format!("Could not write to Discord: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("Could not flush Discord connection: {e}"))
}

fn read_frame<R: Read>(reader: &mut R) -> Result<(u32, Value), String> {
    let mut header = [0u8; 8];
    reader
        .read_exact(&mut header)
        .map_err(|e| format!("Could not read from Discord: {e}"))?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if length > 4 * 1024 * 1024 {
        return Err("Discord RPC message is too large".to_string());
    }
    let mut data = vec![0u8; length];
    reader
        .read_exact(&mut data)
        .map_err(|e| format!("Could not read from Discord: {e}"))?;
    let value = serde_json::from_slice(&data)
        .map_err(|e| format!("Invalid Discord RPC message: {e}"))?;
    Ok((opcode, value))
}

#[cfg(unix)]
fn connect_ipc() -> Result<IpcStream, String> {
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::Duration;

    let mut bases: Vec<PathBuf> = Vec::new();
    let mut push_base = |path: PathBuf| {
        if !path.as_os_str().is_empty() && !bases.contains(&path) {
            bases.push(path);
        }
    };
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        push_base(PathBuf::from(dir));
    }
    if let Some(dir) = dirs::runtime_dir() {
        push_base(dir);
    }
    push_base(std::env::temp_dir());
    for key in ["TMPDIR", "TMP", "TEMP"] {
        if let Ok(dir) = std::env::var(key) {
            push_base(PathBuf::from(dir));
        }
    }

    const SUBPATHS: &[&str] = &[
        "",
        "app/com.discordapp.Discord",
        "app/com.discordapp.DiscordCanary",
        "dev.vencord.Vesktop",
        ".flatpak/com.discordapp.Discord/xdg-run",
        ".flatpak/com.discordapp.DiscordCanary/xdg-run",
        ".flatpak/dev.vencord.Vesktop/xdg-run",
        "snap.discord",
        "snap.discord-canary",
    ];

    for base in &bases {
        for index in 0..10 {
            let name = format!("discord-ipc-{index}");
            for subpath in SUBPATHS {
                let path = if subpath.is_empty() {
                    base.join(&name)
                } else {
                    base.join(subpath).join(&name)
                };
                if let Ok(stream) = UnixStream::connect(&path) {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                    return Ok(stream);
                }
            }
        }
    }
    Err("Discord IPC socket was not found".to_string())
}

#[cfg(windows)]
fn connect_ipc() -> Result<IpcStream, String> {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;

    for index in 0..10 {
        let path = format!(r"\\?\pipe\discord-ipc-{index}");
        if let Ok(file) = OpenOptions::new().access_mode(0x3).open(&path) {
            return Ok(file);
        }
    }
    Err("Discord IPC pipe was not found".to_string())
}

fn wait_for_ready(stream: &mut IpcStream) -> Result<(), String> {
    for _ in 0..10 {
        let (opcode, value) = read_frame(stream)?;
        match opcode {
            1 => {
                if value.get("evt").and_then(Value::as_str) == Some("READY") {
                    return Ok(());
                }
            }
            2 => {
                let message = value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Discord rejected the connection");
                return Err(format!("Discord RPC closed the connection: {message}"));
            }
            3 => {
                let _ = write_frame(stream, 4, &value);
            }
            _ => {}
        }
    }
    Err("Discord RPC did not become ready".to_string())
}

impl DiscordPresence {
    /// Connect to a running Discord client and publish this game's activity.
    /// Returns `None` when Discord is not running or rejects the connection.
    pub fn start(entry: &GameEntry) -> Option<Self> {
        let mut stream = connect_ipc().ok()?;
        let handshake = json!({ "v": 1, "client_id": APPLICATION_ID });
        write_frame(&mut stream, 0, &handshake).ok()?;
        wait_for_ready(&mut stream).ok()?;
        let mut presence = Self {
            stream,
            pid: std::process::id(),
            cleared: false,
            started_at_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };
        presence.set_activity(entry, None).ok()?;
        Some(presence)
    }

    fn set_activity(&mut self, entry: &GameEntry, title: Option<&str>) -> Result<(), String> {
        let activity = activity_payload(entry, self.started_at_unix, title);
        let command = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": self.pid,
                "activity": activity,
            },
            "nonce": next_nonce(),
        });
        write_frame(&mut self.stream, 1, &command)
    }

    pub fn update_title(&mut self, entry: &GameEntry, title: &str) {
        let _ = self.set_activity(entry, Some(title));
    }

    pub fn clear(&mut self) {
        if self.cleared {
            return;
        }
        self.cleared = true;
        let command = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": self.pid,
                "activity": Value::Null,
            },
            "nonce": next_nonce(),
        });
        let _ = write_frame(&mut self.stream, 1, &command);
        let _ = write_frame(&mut self.stream, 2, &json!({}));
    }
}

impl Drop for DiscordPresence {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(icon: &str, preview: &str, app_icon: &str) -> GameEntry {
        GameEntry {
            id: "gta-5".to_string(),
            name: "Grand Theft Auto V".to_string(),
            description: String::new(),
            authors: Vec::new(),
            url: "https://example.com/game".to_string(),
            icon: icon.to_string(),
            app_icon: app_icon.to_string(),
            preview: preview.to_string(),
            block_ads: true,
            embed: false,
            embed_sandbox: String::new(),
            embed_allow: String::new(),
            embed_referrer_policy: String::new(),
            embed_ignore_x_frame: false,
            focus_iframe: false,
            extensions: Vec::new(),
            prefetch_assets: false,
        }
    }

    #[test]
    fn artwork_prefers_catalog_icon_then_preview_then_app_icon() {
        assert_eq!(
            artwork_url(&entry(
                "https://example.com/icon.png",
                "https://example.com/preview.jpg",
                "https://example.com/favicon.png"
            )),
            "https://example.com/icon.png"
        );
        assert_eq!(
            artwork_url(&entry(
                "",
                "https://example.com/preview.jpg",
                "https://example.com/favicon.png"
            )),
            "https://example.com/preview.jpg"
        );
        assert_eq!(
            artwork_url(&entry("", "", "https://example.com/favicon.png")),
            "https://example.com/favicon.png"
        );
    }

    #[test]
    fn artwork_skips_formats_discord_cannot_render() {
        assert_eq!(
            artwork_url(&entry(
                "https://example.com/favicon.ico?v=1",
                "https://example.com/preview.jpg",
                "https://example.com/favicon.ico"
            )),
            "https://example.com/preview.jpg"
        );
        assert_eq!(
            artwork_url(&entry(
                "https://example.com/icon.svg",
                "",
                "https://example.com/favicon.png"
            )),
            "https://example.com/favicon.png"
        );
        assert_eq!(
            artwork_url(&entry(
                "https://example.com/favicon.ico",
                "https://example.com/icon.svg",
                "https://example.com/favicon.ico"
            )),
            ""
        );
    }

    #[test]
    fn activity_payload_uses_external_artwork_and_game_name() {
        let game = entry(
            "https://example.com/icon.png",
            "https://example.com/preview.jpg",
            "",
        );
        let payload = activity_payload(&game, 1234, None);
        assert_eq!(payload["name"], "Grand Theft Auto V");
        assert_eq!(payload["details"], "Grand Theft Auto V");
        assert!(payload.get("state").is_none());
        assert_eq!(payload["type"], 0);
        assert_eq!(payload["timestamps"]["start"], 1234000);
        assert_eq!(
            payload["assets"]["large_image"],
            "https://example.com/icon.png"
        );
        assert_eq!(payload["assets"]["large_text"], "Grand Theft Auto V");
    }

    #[test]
    fn activity_omits_assets_without_artwork() {
        let game = entry("", "", "");
        let payload = activity_payload(&game, 1234, None);
        assert!(payload.get("assets").is_none());
    }

    #[test]
    fn frames_round_trip_and_reject_oversized_messages() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 1, &json!({ "hello": "world" })).unwrap();
        let mut cursor = std::io::Cursor::new(buf);
        let (opcode, value) = read_frame(&mut cursor).unwrap();
        assert_eq!(opcode, 1);
        assert_eq!(value["hello"], "world");

        let mut huge = [0u8; 8];
        huge[..4].copy_from_slice(&1u32.to_le_bytes());
        huge[4..].copy_from_slice(&(5u32 * 1024 * 1024).to_le_bytes());
        let mut cursor = std::io::Cursor::new(huge);
        assert!(read_frame(&mut cursor).is_err());
    }
}
