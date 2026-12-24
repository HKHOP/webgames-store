use crate::catalog::GameEntry;
use crate::games;
use crate::integration;
use crate::runtime;
#[cfg(target_os = "linux")]
use crate::shortcuts;
use crate::util;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub fn runtime_exe_in(game_dir: &Path) -> PathBuf {
    let exe_rel = runtime::exe_relative().unwrap_or_else(|_| {
        if cfg!(target_os = "windows") {
            "chrome-win64/chrome.exe".to_string()
        } else {
            "chrome-linux64/chrome".to_string()
        }
    });
    game_dir.join("runtime").join(exe_rel)
}

pub fn apply_gpu_preferences(runtime_exe: Option<&Path>) {
    #[cfg(target_os = "windows")]
    {
        if let Ok(exe) = std::env::current_exe() {
            set_windows_gpu_preference(&exe);
        }
        if let Some(path) = runtime_exe {
            set_windows_gpu_preference(path);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = runtime_exe;
    }
}

#[cfg(target_os = "windows")]
fn set_windows_gpu_preference(exe: &Path) {
    let exe_str = exe.to_string_lossy().to_string();
    let mut cmd = Command::new("reg");
    cmd.args([
        "add",
        r"HKCU\Software\Microsoft\DirectX\UserGpuPreferences",
        "/v",
        &exe_str,
        "/t",
        "REG_SZ",
        "/d",
        "GpuPreference=2;",
        "/f",
    ]);
    util::hide_console(&mut cmd);
    let _ = cmd.output();
}

#[cfg(target_os = "linux")]
fn apply_linux_gpu_env(cmd: &mut Command) {
    let nvidia = Path::new("/proc/driver/nvidia/version").exists()
        || Path::new("/sys/module/nvidia").exists();
    if nvidia {
        cmd.env("__NV_PRIME_RENDER_OFFLOAD", "1");
        cmd.env("__GLX_VENDOR_LIBRARY_NAME", "nvidia");
        cmd.env("__VK_LAYER_NV_optimus", "NVIDIA_only");
    } else {
        cmd.env("DRI_PRIME", "1");
    }
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn build_embed_html(entry: &GameEntry) -> String {
    let title = escape_html(&entry.name);
    let src = escape_html(&entry.url);
    let mut attrs = String::new();
    if !entry.embed_sandbox.trim().is_empty() {
        attrs.push_str(&format!(
            " sandbox=\"{}\"",
            escape_html(entry.embed_sandbox.trim())
        ));
    }
    if !entry.embed_allow.trim().is_empty() {
        attrs.push_str(&format!(
            " allow=\"{}\"",
            escape_html(entry.embed_allow.trim())
        ));
    }
    if !entry.embed_referrer_policy.trim().is_empty() {
        attrs.push_str(&format!(
            " referrerpolicy=\"{}\"",
            escape_html(entry.embed_referrer_policy.trim())
        ));
    }
    format!(
        "<!doctype html>\n\
<html lang=\"en\">\n\
<head>\n\
  <meta charset=\"utf-8\">\n\
  <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
  <title>{title}</title>\n\
  <style>\n\
    html, body {{ margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; background: #000; }}\n\
    iframe {{ display: block; border: 0; width: 100%; height: 100%; }}\n\
  </style>\n\
</head>\n\
<body>\n\
  <iframe src=\"{src}\" title=\"{title}\"{attrs} allowfullscreen></iframe>\n\
</body>\n\
</html>\n"
    )
}

fn handle_embed_client(mut stream: TcpStream, html: &[u8]) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 8192];
    let Ok(read) = stream.read(&mut buf) else {
        return;
    };
    if read == 0 {
        return;
    }
    let request = String::from_utf8_lossy(&buf[..read]);
    let mut parts = request.lines().next().unwrap_or_default().split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or("/");

    let response = if path == "/favicon.ico" {
        "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_string()
    } else if path == "/" || path == "/index.html" {
        let len = html.len();
        format!(
            "HTTP/1.1 200 OK\r\n\
Content-Type: text/html; charset=utf-8\r\n\
Content-Length: {len}\r\n\
Cache-Control: no-store\r\n\
Cross-Origin-Opener-Policy: same-origin\r\n\
Cross-Origin-Embedder-Policy: credentialless\r\n\
Connection: close\r\n\
\r\n"
        )
    } else {
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
    };

    if stream.write_all(response.as_bytes()).is_err() {
        return;
    }
    if (path == "/" || path == "/index.html") && method != "HEAD" {
        let _ = stream.write_all(html);
    }
    let _ = stream.flush();
}

fn start_embed_server(id: &str, html: String) -> Result<u16, String> {
    let preferred = util::embed_port(id);
    let listener = TcpListener::bind(("127.0.0.1", preferred))
        .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
        .map_err(|e| format!("Could not start the local embed wrapper: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Could not inspect the local embed wrapper port: {e}"))?
        .port();
    let html_bytes = std::sync::Arc::new(html.into_bytes());
    std::thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(stream) = incoming else {
                continue;
            };
            let body = std::sync::Arc::clone(&html_bytes);
            std::thread::spawn(move || {
                handle_embed_client(stream, &body);
            });
        }
    });
    Ok(port)
}

fn prepare_embed_xframe_extension(game_dir: &Path, url: &str) -> Result<PathBuf, String> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|e| format!("Invalid game URL for embed extension: {e}"))?;
    let scheme = parsed.scheme();
    let host = parsed
        .host_str()
        .ok_or_else(|| "Game URL has no host for embed extension.".to_string())?;
    if !matches!(scheme, "http" | "https") {
        return Err("Embed extension only supports http/https URLs.".to_string());
    }

    let ext_dir = game_dir.join("embed-ext");
    std::fs::create_dir_all(&ext_dir)
        .map_err(|e| format!("Could not create embed extension folder: {e}"))?;

    let mut host_permissions = vec![
        format!("{scheme}://{host}/*"),
        "http://127.0.0.1/*".to_string(),
    ];
    if host.contains('.') && !host.contains(':') && host.parse::<std::net::Ipv4Addr>().is_err() {
        host_permissions.push(format!("{scheme}://*.{host}/*"));
    }
    let manifest = serde_json::json!({
        "manifest_version": 3,
        "name": "WebGames Store Embed Helper",
        "version": "1.0",
        "permissions": ["declarativeNetRequest"],
        "host_permissions": host_permissions,
        "declarative_net_request": {
            "rule_resources": [
                {
                    "id": "embed_headers",
                    "enabled": true,
                    "path": "rules.json"
                }
            ]
        }
    });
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
                "urlFilter": format!("||{host}^"),
                "resourceTypes": ["sub_frame"]
            }
        }
    ]);

    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    let rules_bytes = serde_json::to_vec_pretty(&rules).map_err(|e| e.to_string())?;
    std::fs::write(ext_dir.join("manifest.json"), manifest_bytes)
        .map_err(|e| format!("Could not write embed extension manifest: {e}"))?;
    std::fs::write(ext_dir.join("rules.json"), rules_bytes)
        .map_err(|e| format!("Could not write embed extension rules: {e}"))?;
    Ok(ext_dir)
}

fn spawn_embed_host(id: &str) -> Result<(), String> {
    let exe = integration::self_command_path()?;
    let mut cmd = Command::new(exe);
    cmd.args(["--launch", id]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    {
        use std::process::Stdio;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start the embed launcher: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Refresh catalog-owned fields (embed flags, URL, etc.) from the cached
/// catalog before launching so installed games pick up catalog updates without
/// being reinstalled.
fn refresh_entry_from_cache(game: &mut games::InstalledGame) {
    if let Ok(cached) = crate::catalog::cached_response(false) {
        if let Some(entry) = cached.games.iter().find(|e| e.id == game.entry.id) {
            if games::apply_catalog_entry(game, entry) {
                let _ = games::save_installed(game);
            }
        }
    }
}

/// Entry point used by the Store UI. Embed games delegate to a detached
/// `--launch <id>` helper so the localhost iframe wrapper stays alive even if
/// the Store window is closed, and shuts down when the game window exits.
pub fn launch_installed_game(id: &str) -> Result<(), String> {
    let Some(mut game) = games::find_installed(id)? else {
        return Err(format!("Game '{id}' is not installed."));
    };
    refresh_entry_from_cache(&mut game);
    if game.entry.embed {
        return spawn_embed_host(id);
    }
    launch_game_inner(&game, false)
}

/// Entry point used by `webgames-store --launch <id>` (CLI and shortcuts).
pub fn launch_installed_game_cli(id: &str) -> Result<(), String> {
    let Some(mut game) = games::find_installed(id)? else {
        return Err(format!("Game '{id}' is not installed."));
    };
    refresh_entry_from_cache(&mut game);
    launch_game_inner(&game, game.entry.embed)
}

fn launch_game_inner(game: &games::InstalledGame, wait_for_exit: bool) -> Result<(), String> {
    let id = game.entry.id.as_str();
    let dir = games::game_dir(game)?;
    let exe = runtime_exe_in(&dir);
    if !exe.is_file() {
        return Err(
            "The Chromium runtime is missing for this game. Open WebGames Store and reinstall it."
                .to_string(),
        );
    }
    let profile = dir.join("profile");
    std::fs::create_dir_all(&profile)
        .map_err(|e| format!("Could not create the game profile folder: {e}"))?;

    apply_gpu_preferences(Some(&exe));

    #[cfg(target_os = "linux")]
    {
        // Keep desktop entries in sync with the current app id even for games
        // installed by an older version, so the window gets its game icon.
        let icon = games::find_saved_icon(&dir);
        if let Err(err) = shortcuts::create_shortcuts(game, icon.as_deref()) {
            util::log_launch_error(id, &format!("Could not refresh shortcuts: {err}"));
        }
    }

    let launch_url = if game.entry.embed {
        let port = start_embed_server(id, build_embed_html(&game.entry))?;
        util::embed_url_for_port(port)
    } else {
        game.entry.url.clone()
    };

    let mut cmd = Command::new(&exe);
    cmd.arg(format!("--app={launch_url}"));
    cmd.arg(format!("--user-data-dir={}", profile.to_string_lossy()));
    let mut extensions: Vec<PathBuf> = Vec::new();
    if game.entry.block_ads {
        match crate::adblock::ensure_installed() {
            Ok(Some(extension)) => extensions.push(extension),
            Ok(None) => util::log_launch_error(
                id,
                "Ad blocking is enabled for this game, but the bundled uBlock Origin Lite files are unavailable.",
            ),
            Err(err) => util::log_launch_error(id, &format!("Could not prepare uBlock Origin Lite: {err}")),
        }
    }
    if game.entry.embed && game.entry.embed_ignore_x_frame {
        match prepare_embed_xframe_extension(&dir, &game.entry.url) {
            Ok(extension) => extensions.push(extension),
            Err(err) => util::log_launch_error(id, &format!("Could not prepare embed header helper: {err}")),
        }
    } else {
        let stale = dir.join("embed-ext");
        if stale.exists() {
            let _ = std::fs::remove_dir_all(stale);
        }
    }
    if !extensions.is_empty() {
        let list = extensions
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(",");
        cmd.arg(format!("--load-extension={list}"));
    }
    cmd.arg("--no-first-run");
    cmd.arg("--no-default-browser-check");
    cmd.arg("--disable-features=Translate,MediaRouter,OptimizationHints");
    // Chrome for Testing shows a "only for automated testing" infobar, and the
    // WebGPU flag below triggers the unsupported-flags warning. `test-type=gpu`
    // is the condition Chrome's startup infobar code checks to skip both (any
    // test type skips the flags warning; the Chrome for Testing bar needs gpu).
    cmd.arg("--test-type=gpu");
    cmd.arg("--enable-unsafe-webgpu");
    cmd.arg("--ignore-gpu-blocklist");
    cmd.arg("--enable-gpu-rasterization");
    cmd.arg("--force-high-performance-gpu");
    cmd.arg("--hide-crash-restore-bubble");
    cmd.arg("--window-size=1280,800");
    #[cfg(target_os = "linux")]
    {
        // Do not add `--enable-features=Vulkan` here: current Chrome defaults
        // to the native Wayland platform, and its Wayland surface factory is
        // not compatible with Vulkan, which renders the game window black.
        // WebGPU still reaches Vulkan through Dawn without that feature flag.
        // The class matches the game's desktop entry id so X11 window managers
        // group it correctly. Wayland uses Chrome's own app id instead (see
        // `util::wayland_app_id`), which the desktop entry also matches.
        cmd.arg(format!("--class={}", util::wayland_app_id(&launch_url)));
        apply_linux_gpu_env(&mut cmd);
    }
    cmd.current_dir(&dir);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not launch the Chromium runtime: {e}"))?;

    let mut updated = game.clone();
    updated.last_launched_at = Some(util::now_unix());
    let _ = games::save_installed(&updated);

    if wait_for_exit {
        let _ = child.wait();
    } else {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embed_html_escapes_attributes_and_preserves_iframe_options() {
        let entry = GameEntry {
            id: "gta-5".to_string(),
            name: "Grand Theft Auto V \"Test\"".to_string(),
            description: String::new(),
            url: "https://gta5.wasmarcade.com/?mode=sandbox&a=1".to_string(),
            icon: String::new(),
            app_icon: String::new(),
            preview: String::new(),
            block_ads: true,
            embed: true,
            embed_sandbox: "allow-scripts allow-same-origin allow-pointer-lock allow-forms"
                .to_string(),
            embed_allow: "cross-origin-isolated; fullscreen; autoplay; gamepad; keyboard-map"
                .to_string(),
            embed_referrer_policy: "no-referrer".to_string(),
            embed_ignore_x_frame: true,
        };
        let html = build_embed_html(&entry);
        assert!(html.contains("src=\"https://gta5.wasmarcade.com/?mode=sandbox&amp;a=1\""));
        assert!(html.contains("title=\"Grand Theft Auto V &quot;Test&quot;\""));
        assert!(html
            .contains("sandbox=\"allow-scripts allow-same-origin allow-pointer-lock allow-forms\""));
        assert!(html
            .contains("allow=\"cross-origin-isolated; fullscreen; autoplay; gamepad; keyboard-map\""));
        assert!(html.contains("referrerpolicy=\"no-referrer\""));
        assert!(html.contains("allowfullscreen"));
    }

    #[test]
    fn embed_xframe_extension_targets_only_game_host_subframes() {
        let temp = std::env::temp_dir().join(format!(
            "wgs-embed-ext-test-{}-{}",
            std::process::id(),
            util::now_unix()
        ));
        let ext_dir =
            prepare_embed_xframe_extension(&temp, "https://wasmarcade.com/gta-5").unwrap();
        let manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(ext_dir.join("manifest.json")).unwrap())
                .unwrap();
        let rules: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(ext_dir.join("rules.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["manifest_version"], 3);
        assert_eq!(
            manifest["host_permissions"],
            serde_json::json!([
                "https://wasmarcade.com/*",
                "http://127.0.0.1/*",
                "https://*.wasmarcade.com/*"
            ])
        );
        assert_eq!(rules[0]["condition"]["urlFilter"], "||wasmarcade.com^");
        assert_eq!(
            rules[0]["condition"]["resourceTypes"],
            serde_json::json!(["sub_frame"])
        );
        let headers = rules[0]["action"]["responseHeaders"]
            .as_array()
            .unwrap();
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
        let _ = std::fs::remove_dir_all(&temp);
    }
}
