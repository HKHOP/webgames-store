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

const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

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

/// Discord's Windows IPC endpoint is a message-mode named pipe, so the 8-byte
/// frame header and the JSON payload have to reach the OS in a single write:
/// two writes are delivered as two separate messages and Discord drops the
/// frame. Build one buffer and write it once (which is equally correct on the
/// Unix stream socket, where the split writes used to work).
fn write_frame<W: Write>(writer: &mut W, opcode: u32, payload: &Value) -> Result<(), String> {
    let data = serde_json::to_vec(payload)
        .map_err(|e| format!("Could not encode Discord RPC message: {e}"))?;
    let length = u32::try_from(data.len())
        .map_err(|_| "Discord RPC message is too large".to_string())?;
    let mut frame = Vec::with_capacity(8 + data.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(&data);
    writer
        .write_all(&frame)
        .map_err(|e| format!("Could not write to Discord: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("Could not flush Discord connection: {e}"))
}

/// Incremental frame reader. A message-mode Windows pipe hands over the whole
/// frame at once, so reading the 8-byte header with `read_exact` swallows the
/// payload that arrived in the same message and the connection then blocks
/// forever waiting for bytes that were already discarded. Unix sockets deliver
/// arbitrary byte runs instead. Buffering whatever arrives and parsing only
/// once a complete frame is present handles both.
struct FrameReader {
    buffer: Vec<u8>,
}

impl FrameReader {
    fn new() -> Self {
        Self {
            buffer: Vec::new(),
        }
    }

    fn read_frame<R: Read>(&mut self, reader: &mut R) -> Result<(u32, Value), String> {
        let mut chunk = [0u8; 8 * 1024];
        loop {
            if let Some(frame) = self.take_frame()? {
                return Ok(frame);
            }
            let read = reader
                .read(&mut chunk)
                .map_err(|e| format!("Could not read from Discord: {e}"))?;
            if read == 0 {
                return Err("Discord closed the connection".to_string());
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    fn take_frame(&mut self) -> Result<Option<(u32, Value)>, String> {
        if self.buffer.len() < 8 {
            return Ok(None);
        }
        let opcode = u32::from_le_bytes([
            self.buffer[0],
            self.buffer[1],
            self.buffer[2],
            self.buffer[3],
        ]);
        let length = u32::from_le_bytes([
            self.buffer[4],
            self.buffer[5],
            self.buffer[6],
            self.buffer[7],
        ]) as usize;
        if length > MAX_FRAME_BYTES {
            return Err("Discord RPC message is too large".to_string());
        }
        if self.buffer.len() < 8 + length {
            return Ok(None);
        }
        let value = serde_json::from_slice(&self.buffer[8..8 + length])
            .map_err(|e| format!("Invalid Discord RPC message: {e}"))?;
        self.buffer.drain(..8 + length);
        Ok(Some((opcode, value)))
    }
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

    // Discord documents `\\?\pipe\discord-ipc-n`; `\\.\pipe\...` is the same
    // object through the DOS device namespace and is accepted by older builds,
    // so try both before giving up on a slot.
    const PREFIXES: &[&str] = &[r"\\?\pipe", r"\\.\pipe"];
    for index in 0..10 {
        for prefix in PREFIXES {
            let path = format!("{prefix}\\discord-ipc-{index}");
            if let Ok(file) = OpenOptions::new().access_mode(0x3).open(&path) {
                return Ok(file);
            }
        }
    }
    Err("Discord IPC pipe was not found".to_string())
}

fn wait_for_ready(stream: &mut IpcStream, reader: &mut FrameReader) -> Result<(), String> {
    for _ in 0..10 {
        let (opcode, value) = reader.read_frame(stream)?;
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
        let mut reader = FrameReader::new();
        let handshake = json!({ "v": 1, "client_id": APPLICATION_ID });
        write_frame(&mut stream, 0, &handshake).ok()?;
        wait_for_ready(&mut stream, &mut reader).ok()?;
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
        let (opcode, value) = FrameReader::new().read_frame(&mut cursor).unwrap();
        assert_eq!(opcode, 1);
        assert_eq!(value["hello"], "world");

        let mut huge = [0u8; 8];
        huge[..4].copy_from_slice(&1u32.to_le_bytes());
        huge[4..].copy_from_slice(&(5u32 * 1024 * 1024).to_le_bytes());
        let mut cursor = std::io::Cursor::new(huge);
        assert!(FrameReader::new().read_frame(&mut cursor).is_err());
    }

    /// A Windows message-mode pipe delivers the header and payload as one read,
    /// so the reader must never split it across two `read_exact` calls.
    #[test]
    fn reads_one_frame_per_message_from_a_single_read() {
        struct OneReadAtATime {
            data: Vec<u8>,
            pos: usize,
        }
        impl Read for OneReadAtATime {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.pos >= self.data.len() {
                    return Ok(0);
                }
                let take = buf.len().min(self.data.len() - self.pos);
                buf[..take].copy_from_slice(&self.data[self.pos..self.pos + take]);
                self.pos += take;
                Ok(take)
            }
        }

        let mut buf = Vec::new();
        write_frame(&mut buf, 1, &json!({ "evt": "READY" })).unwrap();
        write_frame(&mut buf, 1, &json!({ "hello": "again" })).unwrap();
        let mut source = OneReadAtATime {
            data: buf,
            pos: 0,
        };
        let mut reader = FrameReader::new();
        let (opcode, first) = reader.read_frame(&mut source).unwrap();
        assert_eq!(opcode, 1);
        assert_eq!(first["evt"], "READY");
        let (_, second) = reader.read_frame(&mut source).unwrap();
        assert_eq!(second["hello"], "again");
    }

    /// The frame header and the JSON payload must leave in a single write, or
    /// Discord's Windows pipe drops them as two unrelated messages.
    #[test]
    fn writes_a_frame_as_a_single_write() {
        struct CountWrites {
            writes: usize,
            bytes: Vec<u8>,
        }
        impl Write for CountWrites {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.writes += 1;
                self.bytes.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut sink = CountWrites {
            writes: 0,
            bytes: Vec::new(),
        };
        write_frame(&mut sink, 1, &json!({ "hello": "world" })).unwrap();
        assert_eq!(sink.writes, 1);
        let length = u32::from_le_bytes([
            sink.bytes[4],
            sink.bytes[5],
            sink.bytes[6],
            sink.bytes[7],
        ]) as usize;
        assert_eq!(sink.bytes.len(), 8 + length);
    }
}
