#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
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
use std::sync::{Arc, Mutex};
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

pub fn dedicated_graphics_enabled() -> bool {
    util::load_settings().dedicated_graphics
}

/// Whether this machine has hybrid graphics (integrated + discrete GPU).
/// The dedicated-graphics setting is only offered on such machines.
pub fn is_hybrid_graphics() -> bool {
    #[cfg(target_os = "linux")]
    {
        let mut intel = false;
        let mut nvidia = false;
        let mut amd = false;
        if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let is_card = name.strip_prefix("card").map(|rest| {
                    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                });
                if is_card != Some(true) {
                    continue;
                }
                let Ok(vendor) =
                    std::fs::read_to_string(entry.path().join("device/vendor"))
                else {
                    continue;
                };
                match vendor.trim().to_lowercase().as_str() {
                    "0x8086" => intel = true,
                    "0x10de" => nvidia = true,
                    "0x1002" => amd = true,
                    _ => {}
                }
            }
        }
        (intel && (nvidia || amd)) || (nvidia && amd)
    }
    #[cfg(target_os = "windows")]
    {
        use std::sync::OnceLock;
        static HYBRID: OnceLock<bool> = OnceLock::new();
        *HYBRID.get_or_init(windows_is_hybrid_graphics)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
fn windows_is_hybrid_graphics() -> bool {
    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-Command",
        "(Get-CimInstance Win32_VideoController).Name -join ','",
    ]);
    util::hide_console(&mut cmd);
    let Ok(output) = cmd.output() else {
        return false;
    };
    let names = String::from_utf8_lossy(&output.stdout).to_lowercase();
    let intel = names.contains("intel");
    let discrete =
        names.contains("nvidia") || names.contains("geforce") || names.contains("radeon");
    intel && discrete
}

/// Store-only dedicated-graphics setting controls the store executable's
/// own GPU preference. Game runtimes always get the high-performance
/// preference — the setting never applies to games.
pub fn apply_gpu_preferences(runtime_exe: Option<&Path>) {
    #[cfg(target_os = "windows")]
    {
        if let Ok(exe) = std::env::current_exe() {
            set_windows_gpu_preference(&exe, dedicated_graphics_enabled());
        }
        if let Some(path) = runtime_exe {
            set_windows_gpu_preference(path, true);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = runtime_exe;
    }
}

#[cfg(target_os = "windows")]
fn set_windows_gpu_preference(exe: &Path, dedicated: bool) {
    let exe_str = exe.to_string_lossy().to_string();
    let mut cmd = Command::new("reg");
    if dedicated {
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
    } else {
        cmd.args([
            "delete",
            r"HKCU\Software\Microsoft\DirectX\UserGpuPreferences",
            "/v",
            &exe_str,
            "/f",
        ]);
    }
    util::hide_console(&mut cmd);
    let _ = cmd.output();
}

/// Whether a Wayland session is indicated by (session type, display) env
/// values. Separated from the env read so it can be unit-tested.
#[cfg(target_os = "linux")]
fn wayland_session(session_type: Option<&str>, wayland_display: Option<&str>) -> bool {
    session_type.map(|v| v.eq_ignore_ascii_case("wayland")).unwrap_or(false)
        || wayland_display.map(|v| !v.is_empty()).unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn in_wayland_session() -> bool {
    wayland_session(
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
    )
}

/// Apply the store-only dedicated-graphics choice to this process (Linux
/// WebKitGTK rendering). Must run before the Tauri builder starts the
/// webview; takes effect on the next store launch after a toggle.
///
/// Never applied under Wayland: PRIME render offload makes WebKitGTK
/// composite every frame through a cross-GPU copy, which turns plain
/// scrolling of the (2D) store UI into a crawl on hybrid systems. The
/// store stays on the integrated GPU there; X11 keeps the offload.
#[cfg(target_os = "linux")]
pub fn apply_store_gpu_env() {
    if !dedicated_graphics_enabled() || in_wayland_session() {
        return;
    }
    if Path::new("/proc/driver/nvidia/version").exists() || Path::new("/sys/module/nvidia").exists()
    {
        std::env::set_var("__NV_PRIME_RENDER_OFFLOAD", "1");
        std::env::set_var("__GLX_VENDOR_LIBRARY_NAME", "nvidia");
        std::env::set_var("__VK_LAYER_NV_optimus", "NVIDIA_only");
    }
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

pub(crate) fn build_embed_html(entry: &GameEntry) -> String {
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

pub(crate) fn start_embed_server(id: &str, html: String) -> Result<u16, String> {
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

fn start_title_reporter() -> Result<(u16, Arc<Mutex<String>>), String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("Could not start the game bridge: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Could not inspect the game bridge port: {e}"))?
        .port();
    let latest = Arc::new(Mutex::new(String::new()));
    let shared = Arc::clone(&latest);
    std::thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else { continue };
            let mut request = [0u8; 16384];
            let Ok(count) = stream.read(&mut request) else { continue };
            let line = String::from_utf8_lossy(&request[..count]);
            if let Some(target) = line.lines().next().and_then(|line| line.split_whitespace().nth(1)) {
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                if path == "/open" {
                    if let Some(encoded) = query_value(query, "url") {
                        let url = decode_url_component(encoded);
                        if is_http_url(&url) {
                            open_external_url(url);
                        }
                    }
                } else if let Some(encoded) = query_value(query, "title") {
                    let title = decode_url_component(encoded);
                    let title = title.trim();
                    if !title.is_empty() {
                        if let Ok(mut value) = shared.lock() {
                            *value = title.chars().take(128).collect();
                        }
                    }
                }
            }
            let _ = stream.write_all(
                b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            );
        }
    });
    Ok((port, latest))
}

fn query_value<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|part| {
        let (name, value) = part.split_once('=')?;
        (name == key).then_some(value)
    })
}

fn is_http_url(value: &str) -> bool {
    reqwest::Url::parse(value)
        .map(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .unwrap_or(false)
}

fn open_external_url(url: String) {
    let _ = &url;
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        {
            use std::process::Stdio;
            for (program, args) in [("xdg-open", &[][..]), ("gio", &["open"][..])] {
                let mut cmd = Command::new(program);
                cmd.args(args).arg(&url);
                // The AppImage runtime prepends its bundled libraries to
                // LD_LIBRARY_PATH; don't leak them into the host browser.
                cmd.env_remove("LD_LIBRARY_PATH");
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                if let Ok(status) = cmd.status() {
                    if status.success() {
                        return;
                    }
                }
            }
            util::log_launch_error("external-link", &format!("Could not open URL in the default browser: {url}"));
        }
        #[cfg(target_os = "macos")]
        {
            use std::process::Stdio;
            let _ = Command::new("open")
                .arg(&url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::UI::Shell::ShellExecuteW;
            use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
            let operation: Vec<u16> = "open\0".encode_utf16().collect();
            let file: Vec<u16> = std::ffi::OsStr::new(&url)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    operation.as_ptr(),
                    file.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                );
            }
        }
    });
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_url_component(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                decoded.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        decoded.push(if bytes[index] == b'+' { b' ' } else { bytes[index] });
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn spawn_launch_host(id: &str) -> Result<(), String> {
    let exe = integration::self_command_path()?;
    let mut cmd = Command::new(exe);
    cmd.args(["--launch", id]);
    // The store already waited for (or intentionally skipped) this game's
    // asset pre-download before spawning the launch host, so don't repeat it.
    cmd.env("WEBGAMES_SKIP_ASSET_PREFETCH", "1");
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
        .map_err(|e| format!("Could not start the game launcher: {e}"))?;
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

pub(crate) fn runtime_paths(game: &games::InstalledGame) -> Result<(PathBuf, PathBuf), String> {
    let dir = games::game_dir(game)?;
    Ok((dir.join("runtime"), dir.join("profile")))
}

pub fn is_installed_game_running(game: &games::InstalledGame) -> Result<bool, String> {
    let (runtime_dir, profile) = runtime_paths(game)?;
    Ok(crate::process::is_running(&runtime_dir, &profile))
}

pub fn running_installed_games() -> Result<Vec<String>, String> {
    let mut targets = Vec::new();
    for game in games::installed_games()? {
        // A background asset pre-download runs Chromium (and its helper
        // processes) against the game's profile, but the game itself is not
        // open yet; don't report it as running in the UI.
        if crate::asset_prefetch::prefetch_in_progress(&game) {
            continue;
        }
        let (runtime_dir, profile) = runtime_paths(&game)?;
        targets.push((game.entry.id, runtime_dir, profile));
    }
    Ok(crate::process::running_ids(&targets))
}

pub fn close_installed_game(id: &str) -> Result<(), String> {
    let game = games::find_installed(id)?
        .ok_or_else(|| format!("Game '{id}' is not installed."))?;
    let (runtime_dir, profile) = runtime_paths(&game)?;
    crate::process::close_game(&runtime_dir, &profile)
}

/// Entry point used by the Store UI. Every game delegates to a detached
/// `--launch <id>` helper so the launcher stays alive after the Store window
/// closes (keeping the embed wrapper and Discord Rich Presence alive until the
/// game exits), and shuts down when the game window exits.
pub fn launch_installed_game(id: &str) -> Result<(), String> {
    let Some(mut game) = games::find_installed(id)? else {
        return Err(format!("Game '{id}' is not installed."));
    };
    refresh_entry_from_cache(&mut game);
    let dir = games::game_dir(&game)?;
    if !runtime_exe_in(&dir).is_file() {
        return Err(
            "The Chromium runtime is missing for this game. Open WebGames Store and reinstall it."
                .to_string(),
        );
    }
    if is_installed_game_running(&game)? {
        return Err(format!("{} is already running. Close it first.", game.entry.name));
    }
    spawn_launch_host(id)
}

/// Entry point used by `webgames-store --launch <id>` (CLI and shortcuts).
pub fn launch_installed_game_cli(id: &str) -> Result<(), String> {
    let Some(mut game) = games::find_installed(id)? else {
        return Err(format!("Game '{id}' is not installed."));
    };
    refresh_entry_from_cache(&mut game);
    // Shortcuts and CLI launches prepare assets here; a launch host spawned
    // by the store window sets this env var because the store already did.
    if std::env::var_os("WEBGAMES_SKIP_ASSET_PREFETCH").is_none() {
        crate::asset_prefetch::prepare_cli_launch(&game);
    }
    launch_game_inner(&game)
}

fn launch_game_inner(game: &games::InstalledGame) -> Result<(), String> {
    let id = game.entry.id.as_str();
    let dir = games::game_dir(game)?;
    let (runtime_dir, profile) = runtime_paths(game)?;
    if crate::process::is_running(&runtime_dir, &profile) {
        return Err(format!("{} is already running. Close it first.", game.entry.name));
    }
    let exe = runtime_exe_in(&dir);
    if !exe.is_file() {
        return Err(
            "The Chromium runtime is missing for this game. Open WebGames Store and reinstall it."
                .to_string(),
        );
    }
    std::fs::create_dir_all(&profile)
        .map_err(|e| format!("Could not create the game profile folder: {e}"))?;

    #[cfg(target_os = "windows")]
    initialize_windows_profile(&exe, &profile, id);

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

    let (title_reporter_port, latest_title) = start_title_reporter()?;
    let mut cmd = Command::new(&exe);
    cmd.arg(format!("--app={launch_url}"));
    cmd.arg(format!("--user-data-dir={}", profile.to_string_lossy()));
    let mut extensions: Vec<PathBuf> = Vec::new();
    if game.entry.block_ads {
        match crate::adblock::cached_extension() {
            Some(extension) => extensions.push(extension),
            None => util::log_launch_error(
                id,
                "Ad blocking is enabled for this game, but uBlock Origin Lite has not been downloaded yet. Reinstall or repair the game from the store to download it.",
            ),
        }
    }
    let stale = dir.join("embed-ext");
    if stale.exists() {
        let _ = std::fs::remove_dir_all(stale);
    }
    if game.entry.embed && game.entry.embed_ignore_x_frame {
        match crate::xframe::cached_extension() {
            Some(extension) => extensions.push(extension),
            None => util::log_launch_error(
                id,
                "The X-Frame-Options extension has not been downloaded yet. Reinstall or repair the game from the store to download it.",
            ),
        }
    }
    if game.entry.focus_iframe {
        match crate::focus::prepare_extension(&dir, &game.entry.url) {
            Ok(extension) => extensions.push(extension),
            Err(err) => util::log_launch_error(
                id,
                &format!("Could not prepare the page focus extension: {err}"),
            ),
        }
    } else {
        let stale_focus = dir.join("page-focus-ext");
        if stale_focus.exists() {
            let _ = std::fs::remove_dir_all(stale_focus);
        }
    }
    let icon_path = games::find_saved_icon(&dir);
    match crate::window_title::prepare_extension(
        &dir,
        &game.entry.name,
        title_reporter_port,
        icon_path.as_deref(),
    ) {
        Ok(extension) => extensions.push(extension),
        Err(err) => util::log_launch_error(
            id,
            &format!("Could not prepare the fixed window title extension: {err}"),
        ),
    }
    match crate::external_links::prepare_extension(&dir, title_reporter_port) {
        Ok(extension) => extensions.push(extension),
        Err(err) => util::log_launch_error(
            id,
            &format!("Could not prepare the external links extension: {err}"),
        ),
    }
    // Per-game extensions declared in the catalog: they live in this game's
    // own folder and are loaded only here. Downloads happen at install /
    // update time, never at launch.
    if game.entry.extensions.is_empty() {
        let stale = dir.join("extensions");
        if stale.exists() {
            let _ = std::fs::remove_dir_all(stale);
        }
    } else {
        crate::game_extension::prune_removed(&dir, &game.entry.extensions);
        for extension in &game.entry.extensions {
            match crate::game_extension::cached_extension(&dir, extension) {
                Some(path) => extensions.push(path),
                None => util::log_launch_error(
                    id,
                    &format!(
                        "The {} extension for this game has not been downloaded yet. Reinstall or repair the game from the store to download it.",
                        extension.title()
                    ),
                ),
            }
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
        // Native Wayland + Vulkan is rejected by Chrome's Wayland surface
        // factory, and on hybrid Intel/NVIDIA laptops Chrome's Wayland
        // shared-image path fails across GPUs (black WebGPU canvas). Run game
        // windows through XWayland instead, where Vulkan works with the
        // discrete GPU. The class matches the game's desktop entry id /
        // StartupWMClass so KDE groups the X11 window and uses its game icon.
        cmd.arg("--ozone-platform=x11");
        cmd.arg("--enable-features=Vulkan");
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

    let mut presence = crate::discord::DiscordPresence::start(&game.entry);
    let mut last_title = String::new();
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) => {}
        }
        if let Ok(title) = latest_title.lock() {
            let title = title.clone();
            if !title.is_empty() && title != last_title {
                last_title = title.clone();
                if let Some(presence) = presence.as_mut() {
                    presence.update_title(&game.entry, &title);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(800));
    }
    if let Some(presence) = presence.as_mut() {
        presence.clear();
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn initialize_windows_profile(exe: &Path, profile: &Path, id: &str) {
    // A fresh Chrome for Testing profile can show its first app window before
    // Chromium has finished initializing the profile. That leaves a blank
    // window on the first Windows launch; the next launch works after Local
    // State exists. Initialize the profile headlessly before opening the game.
    if profile.join("Local State").is_file() {
        return;
    }
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new(exe);
    cmd.args([
        "--headless=new",
        "--disable-gpu",
        "--disable-extensions",
        "--no-first-run",
        "--no-default-browser-check",
        "--dump-dom",
        "about:blank",
    ]);
    cmd.arg(format!("--user-data-dir={}", profile.to_string_lossy()));
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match cmd.status() {
        Ok(status) if status.success() && profile.join("Local State").is_file() => {}
        Ok(status) => util::log_launch_error(
            id,
            &format!("Chrome profile initialization exited with status {status}; continuing launch."),
        ),
        Err(err) => util::log_launch_error(
            id,
            &format!("Could not initialize the Chrome profile before launch: {err}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_detection_from_session_env() {
        assert!(wayland_session(Some("wayland"), None));
        assert!(wayland_session(Some("Wayland"), None));
        assert!(wayland_session(None, Some("wayland-1")));
        assert!(wayland_session(Some("x11"), Some("wayland-0")));
        assert!(!wayland_session(Some("x11"), None));
        assert!(!wayland_session(Some("tty"), Some("")));
        assert!(!wayland_session(None, None));
    }

    #[test]
    fn embed_html_escapes_attributes_and_preserves_iframe_options() {
        let entry = GameEntry {
            id: "gta-5".to_string(),
            name: "Grand Theft Auto V \"Test\"".to_string(),
            description: String::new(),
            authors: Vec::new(),
            url: "https://wasmarcade.com/gta-5?a=1".to_string(),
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
            focus_iframe: false,
            extensions: Vec::new(),
            prefetch_assets: false,
        };
        let html = build_embed_html(&entry);
        assert!(html.contains("src=\"https://wasmarcade.com/gta-5?a=1\""));
        assert!(html.contains("title=\"Grand Theft Auto V &quot;Test&quot;\""));
        assert!(html
            .contains("sandbox=\"allow-scripts allow-same-origin allow-pointer-lock allow-forms\""));
        assert!(html
            .contains("allow=\"cross-origin-isolated; fullscreen; autoplay; gamepad; keyboard-map\""));
        assert!(html.contains("referrerpolicy=\"no-referrer\""));
        assert!(html.contains("allowfullscreen"));
    }
}
