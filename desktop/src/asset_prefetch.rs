#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
//! Background asset pre-download for games flagged `prefetch_assets` in the
//! catalog (Unity-style loaders that download game data behind a loading
//! screen on first load).
//!
//! After install — or before a launch when the download is still pending —
//! the game runs once in headless Chromium against its real profile while
//! the store watches over a minimal DevTools-protocol client: a percentage
//! shown by the page becomes Downloads progress, otherwise network traffic
//! gives an indeterminate "downloading" task. When the page is done (100%,
//! or network idle with no loading text), the headless browser is closed and
//! an `assets-prefetched.json` marker is written atomically, so the game is
//! playable from cache from then on.
//!
//! Safeguards: the marker is only written after the headless process has
//! exited (power loss mid-download leaves at most a stray `.tmp` file and a
//! partial HTTP cache Chromium discards itself — the next attempt simply
//! retries). A per-game lock file stops overlapping runs and is stolen back
//! once stale. Failures write a 7-day failed marker so a game whose loading
//! screen detection never triggers does not re-run this on every launch.
//! Nothing on failure touches the profile or the installed game.

use crate::games::{self, InstalledGame};
use crate::util::{self, ProgressEvent};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use tauri::AppHandle;

const MARKER_FILE: &str = "assets-prefetched.json";
const MARKER_TMP_FILE: &str = ".assets-prefetched.json.tmp";
const FAILED_FILE: &str = "assets-prefetch-failed.json";
const LOCK_FILE: &str = "assets-prefetch.lock";
const OVERALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MIN_RUNTIME: Duration = Duration::from_secs(90);
const IDLE_DONE: Duration = Duration::from_secs(45);
const STALL_AFTER: Duration = Duration::from_secs(180);
const LOCK_STALE_SECS: u64 = 20 * 60;
const FAILED_TTL_SECS: u64 = 7 * 24 * 60 * 60;
const CANCELLED_ERR: &str = "skipped by user";
/// The one game whose asset pre-download is currently running. A launch
/// asking for the same game waits for it to finish instead of opening a
/// second Chromium against the same profile.
static ACTIVE_GAME: Mutex<Option<String>> = Mutex::new(None);
static ACTIVE_GAME_CHANGED: Condvar = Condvar::new();
/// Set when the user presses Skip for the active game's asset download.
static CANCEL_REQUESTED: Mutex<Option<String>> = Mutex::new(None);

fn cancel_requested(game_id: &str) -> bool {
    CANCEL_REQUESTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_deref()
        == Some(game_id)
}

fn clear_cancel_request(game_id: &str) {
    let mut cancel = CANCEL_REQUESTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cancel.as_deref() == Some(game_id) {
        *cancel = None;
    }
}

struct ActiveGameGuard {
    game_id: String,
}

impl Drop for ActiveGameGuard {
    fn drop(&mut self) {
        clear_cancel_request(&self.game_id);
        let mut active = ACTIVE_GAME
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.as_deref() == Some(self.game_id.as_str()) {
            *active = None;
        }
        ACTIVE_GAME_CHANGED.notify_all();
    }
}

pub fn marker_path(dir: &Path) -> PathBuf {
    dir.join(MARKER_FILE)
}

fn read_marker_url(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value.get("url")?.as_str().map(str::to_string)
}

/// Whether this game's assets were fully pre-downloaded for its current URL.
pub fn is_prefetched(dir: &Path, url: &str) -> bool {
    !url.is_empty() && read_marker_url(&marker_path(dir)).as_deref() == Some(url)
}

/// Whether a recent failed attempt should suppress auto-retry (the game
/// still downloads its assets on a normal launch).
pub fn failed_recently(dir: &Path, url: &str) -> bool {
    let path = dir.join(FAILED_FILE);
    if read_marker_url(&path).as_deref() != Some(url) {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return false;
    };
    let failed_at: u64 = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("failed_at")?.as_u64())
        .unwrap_or(0);
    failed_at > 0 && util::now_unix().saturating_sub(failed_at) < FAILED_TTL_SECS
}

pub fn clear_failed_marker(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(FAILED_FILE));
}

/// Whether this game still wants a background asset download: flagged in
/// the catalog, no completion marker for its URL, no recent failure.
/// (Never on iOS/Android: there is no headless Chromium to run there.)
pub fn needs_prefetch(game: &InstalledGame) -> bool {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = game;
        false
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        if !game.entry.prefetch_assets {
            return false;
        }
        let Ok(dir) = games::game_dir(game) else {
            return false;
        };
        !is_prefetched(&dir, &game.entry.url) && !failed_recently(&dir, &game.entry.url)
    }
}

/// Whether this game's background asset pre-download is currently active
/// (in this process or in another store/launch process holding its lock).
/// The UI uses this to avoid reporting the hidden headless browser as the
/// game itself running, and to keep showing the game as still downloading.
pub fn prefetch_in_progress(game: &InstalledGame) -> bool {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = game;
        false
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        {
            let active = ACTIVE_GAME
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if active.as_deref() == Some(game.entry.id.as_str()) {
                return true;
            }
        }
        let Ok(dir) = games::game_dir(game) else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(dir.join(LOCK_FILE)) else {
            return false;
        };
        let mut parts = text.trim().split(':');
        let pid: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let started_at: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        started_at > 0
            && util::now_unix().saturating_sub(started_at) < LOCK_STALE_SECS
            && (pid == 0 || pid_alive(pid))
    }
}

fn emit(
    app: Option<&AppHandle>,
    game: &InstalledGame,
    stage: &str,
    downloaded: u64,
    total: Option<u64>,
    message: String,
) {
    let Some(app) = app else {
        return;
    };
    crate::runtime::emit_progress(
        app,
        ProgressEvent {
            kind: "assets".to_string(),
            game_id: Some(game.entry.id.clone()),
            version: None,
            stage: stage.to_string(),
            downloaded,
            total,
            message: Some(message),
        },
    );
}

/// Stop the active asset pre-download for `game_id` (the UI's Skip button).
/// Returns whether there was a running download to skip. The headless browser
/// is closed and a failed marker is written so the game opens directly next
/// time instead of retrying the background download.
pub fn skip_prefetch(game_id: &str) -> Result<bool, String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = game_id;
        Ok(false)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        {
            let active = ACTIVE_GAME
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if active.as_deref() == Some(game_id) {
                drop(active);
                let mut cancel = CANCEL_REQUESTED
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                *cancel = Some(game_id.to_string());
                return Ok(true);
            }
        }
        // Another store/launch process may own the prefetch (for example a
        // detached launch host). Stop its headless browser and mark it skipped.
        let Some(game) = games::find_installed(game_id)? else {
            return Ok(false);
        };
        if !prefetch_in_progress(&game) {
            return Ok(false);
        }
        let dir = games::game_dir(&game)?;
        write_failed_marker(&dir, &game.entry.url, CANCELLED_ERR);
        let _ = crate::launcher::close_installed_game(game_id);
        Ok(true)
    }
}

/// Kick off a background pre-download (used right after install). Only one
/// runs at a time across the whole store; extra requests are dropped — the
/// launch path will pick the game up when it is played.
pub fn spawn_prefetch(app: AppHandle, game_id: String) {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = (app, game_id);
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        // Hold a download guard from the moment the prefetch is requested
        // (before the install command returns) until the thread finishes, so
        // the background keep-alive never sees a gap between the install and
        // its asset pre-download.
        let guard = crate::background::begin_download();
        std::thread::spawn(move || {
            let _guard = guard;
            let _ = run_and_emit(&app, &game_id);
        });
    }
}

/// Run the pre-download for one game, emitting `assets` progress, and
/// return Err with a user-facing reason on any failure. On failure the
/// game is untouched: no marker is written and the profile is left to
/// download on a normal launch instead.
pub fn run_and_emit(app: &AppHandle, game_id: &str) -> Result<(), String> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = (app, game_id);
        return Err("Asset pre-download is not supported on this platform.".to_string());
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let game = games::find_installed(game_id)?
            .ok_or_else(|| format!("Game '{game_id}' is not installed."))?;
        run_for_game(Some(app), &game)
    }
}

/// Blocking pre-download used by command-line/shortcut launches, which have
/// no store window to emit progress to. A failure never blocks the launch:
/// the game then downloads its assets on first open instead.
pub fn prepare_cli_launch(game: &InstalledGame) {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = game;
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        if !needs_prefetch(game)
            || util::load_settings().play_without_asset_download
        {
            return;
        }
        let _ = run_for_game(None, game);
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn run_for_game(app: Option<&AppHandle>, game: &InstalledGame) -> Result<(), String> {
    let _download_guard = crate::background::begin_download();
    let game_id = game.entry.id.as_str();
    let dir = games::game_dir(game)?;
    {
        let mut active = ACTIVE_GAME
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            match active.as_deref() {
                None => {
                    // Another thread may have finished this game while we
                    // were waiting for the lock/condvar.
                    if is_prefetched(&dir, &game.entry.url) {
                        return Ok(());
                    }
                    if failed_recently(&dir, &game.entry.url) {
                        return Err(
                            "A recent asset download attempt did not finish; the game will download on first launch."
                                .to_string(),
                        );
                    }
                    *active = Some(game_id.to_string());
                    clear_cancel_request(game_id);
                    break;
                }
                Some(active_id) if active_id == game_id => {
                    active = ACTIVE_GAME_CHANGED
                        .wait(active)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                Some(active_id) => {
                    return Err(format!(
                        "Another game's asset download is already running ({active_id}); {} will download on first launch instead.",
                        game.entry.name
                    ));
                }
            }
        }
    }
    let _guard = ActiveGameGuard { game_id: game_id.to_string() };
    let result = run_prefetch(app, game);
    match &result {
        Ok(()) => emit(
            app,
            game,
            "done",
            0,
            None,
            format!("{} assets ready to play", game.entry.name),
        ),
        Err(err) if err == CANCELLED_ERR => emit(
            app,
            game,
            "error",
            0,
            None,
            format!(
                "Asset download for {} skipped. It will download on first launch instead.",
                game.entry.name
            ),
        ),
        Err(err) => emit(
            app,
            game,
            "error",
            0,
            None,
            format!(
                "Asset download for {} did not finish ({err}). It will download on first launch instead.",
                game.entry.name
            ),
        ),
    }
    result
}

struct LockGuard {
    path: PathBuf,
    token: String,
}

impl LockGuard {
    fn acquire(dir: &Path) -> Result<Self, String> {
        let path = dir.join(LOCK_FILE);
        loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let token = format!("{}:{}", std::process::id(), util::now_unix());
                    file.write_all(format!("{token}\n").as_bytes())
                        .map_err(|e| format!("Could not write the asset download lock: {e}"))?;
                    return Ok(Self { path, token });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    let mut parts = text.trim().split(':');
                    let pid: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                    let started_at: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                    let fresh = started_at > 0
                        && util::now_unix().saturating_sub(started_at) < LOCK_STALE_SECS
                        && (pid == 0 || pid_alive(pid));
                    if fresh {
                        // Another store/launch process is running this
                        // game's pre-download: wait for its marker instead
                        // of opening a second browser on the same profile.
                        std::thread::sleep(Duration::from_millis(300));
                        continue;
                    }
                    if started_at == 0 {
                        // The owner may have just created the file and not
                        // written its token yet; wait a moment before
                        // treating an empty/malformed lock as stale.
                        let just_created = std::fs::metadata(&path)
                            .and_then(|meta| meta.modified())
                            .ok()
                            .and_then(|modified| modified.elapsed().ok())
                            .map(|age| age < Duration::from_secs(5))
                            .unwrap_or(false);
                        if just_created {
                            std::thread::sleep(Duration::from_millis(150));
                            continue;
                        }
                    }
                    // Stale (a previous run died with the machine): steal it.
                    let _ = std::fs::remove_file(&path);
                }
                Err(err) => return Err(format!("Could not lock the asset download: {err}")),
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn pid_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(target_os = "windows")]
fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            false
        } else {
            CloseHandle(handle);
            true
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn pid_alive(_pid: u32) -> bool {
    true
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Ok(text) = std::fs::read_to_string(&self.path) {
            if text.trim() == self.token {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

fn write_marker(dir: &Path, url: &str) -> Result<(), String> {
    let tmp = dir.join(MARKER_TMP_FILE);
    let payload = json!({
        "url": url,
        "completed_at": util::now_unix(),
    });
    {
        let mut file = std::fs::File::create(&tmp)
            .map_err(|e| format!("Could not write the asset download marker: {e}"))?;
        file.write_all(serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?.as_slice())
            .map_err(|e| format!("Could not write the asset download marker: {e}"))?;
        file.sync_all().ok();
    }
    let dest = marker_path(dir);
    if std::fs::rename(&tmp, &dest).is_ok() {
        return Ok(());
    }
    // Windows does not replace an existing file on rename.
    let _ = std::fs::remove_file(&dest);
    std::fs::rename(&tmp, &dest)
        .map_err(|e| format!("Could not finish the asset download marker: {e}"))?;
    Ok(())
}

fn write_failed_marker(dir: &Path, url: &str, error: &str) {
    let payload = json!({
        "url": url,
        "failed_at": util::now_unix(),
        "error": error,
    });
    if let Ok(data) = serde_json::to_vec_pretty(&payload) {
        let _ = std::fs::write(dir.join(FAILED_FILE), data);
    }
}

fn run_prefetch(app: Option<&AppHandle>, game: &InstalledGame) -> Result<(), String> {
    let dir = games::game_dir(game)?;
    let (runtime_dir, profile) = crate::launcher::runtime_paths(game)?;
    let _ = runtime_dir;
    std::fs::create_dir_all(&profile)
        .map_err(|e| format!("Could not create the game profile folder: {e}"))?;
    // A power loss mid-write can only leave this stray temp file behind.
    let _ = std::fs::remove_file(dir.join(MARKER_TMP_FILE));

    let _lock = LockGuard::acquire(&dir)?;
    if is_prefetched(&dir, &game.entry.url) {
        return Ok(());
    }
    if failed_recently(&dir, &game.entry.url) {
        return Err(
            "A recent asset download attempt did not finish; the game will download on first launch."
                .to_string(),
        );
    }
    if crate::launcher::is_installed_game_running(game)? {
        return Err(format!("{} is already running.", game.entry.name));
    }
    let exe = crate::launcher::runtime_exe_in(&dir);
    if !exe.is_file() {
        return Err("The Chromium runtime is missing for this game.".to_string());
    }
    #[cfg(target_os = "windows")]
    crate::launcher::initialize_windows_profile(&exe, &profile, &game.entry.id);

    let launch_url = if game.entry.embed {
        let port =
            crate::launcher::start_embed_server(&game.entry.id, crate::launcher::build_embed_html(&game.entry))?;
        util::embed_url_for_port(port)
    } else {
        game.entry.url.clone()
    };

    let port = free_port()?;
    let mut cmd = Command::new(&exe);
    cmd.arg(format!("--remote-debugging-port={port}"))
        .arg("--remote-debugging-address=127.0.0.1")
        .arg("--webgames-store-asset-prefetch")
        .arg(format!("--user-data-dir={}", profile.to_string_lossy()))
        .args([
            "--headless=new",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-features=Translate,MediaRouter,OptimizationHints",
            "--test-type=gpu",
            "--enable-unsafe-swiftshader",
            "--ignore-gpu-blocklist",
            "--mute-audio",
            "--autoplay-policy=no-user-gesture-required",
            "--disable-background-timer-throttling",
            "--disable-backgrounding-occluded-windows",
            "--disable-renderer-backgrounding",
            "--hide-crash-restore-bubble",
            "--window-size=1280,800",
        ]);
    // The same extension set a normal launch uses (minus the window-title /
    // external-link reporters, which need a visible window): asset flows
    // like Roblox's depend on them.
    let mut extensions: Vec<PathBuf> = Vec::new();
    if game.entry.block_ads {
        if let Some(path) = crate::adblock::cached_extension() {
            extensions.push(path);
        }
    }
    if game.entry.embed && game.entry.embed_ignore_x_frame {
        if let Some(path) = crate::xframe::cached_extension() {
            extensions.push(path);
        }
    }
    if game.entry.focus_iframe {
        if let Ok(path) = crate::focus::prepare_extension(&dir, &game.entry.url) {
            extensions.push(path);
        }
    }
    for extension in &game.entry.extensions {
        if let Some(path) = crate::game_extension::cached_extension(&dir, extension) {
            extensions.push(path);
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
    cmd.arg(&launch_url);
    cmd.current_dir(&dir);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    emit(
        app,
        game,
        "starting",
        0,
        None,
        format!("Downloading {} assets in the background…", game.entry.name),
    );
    if cancel_requested(&game.entry.id) {
        write_failed_marker(&dir, &game.entry.url, CANCELLED_ERR);
        return Err(CANCELLED_ERR.to_string());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start headless Chromium: {e}"))?;

    let result = monitor(app, game, &mut child, port, &launch_url);
    // Whatever happened, the headless browser goes away and the profile is
    // unlocked before any marker lands or a real launch can follow.
    terminate_headless(&mut child, &game.entry.id);
    match result {
        Ok(()) => {
            clear_failed_marker(&dir);
            write_marker(&dir, &game.entry.url)
        }
        Err(err) => {
            // Only failures after the browser actually started write the
            // failed marker; setup errors (already running, missing runtime,
            // active lock) should not suppress the next attempt.
            write_failed_marker(&dir, &game.entry.url, &err);
            Err(err)
        }
    }
}

fn terminate_headless(child: &mut Child, game_id: &str) {
    let _ = crate::launcher::close_installed_game(game_id);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) => {}
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn free_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Could not reserve a debug port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Could not reserve a debug port: {e}"))?
        .port();
    drop(listener);
    Ok(port)
}

fn child_exited(child: &mut Child) -> Option<String> {
    match child.try_wait() {
        Ok(Some(status)) => Some(status.to_string()),
        Ok(None) => None,
        Err(err) => Some(err.to_string()),
    }
}

fn poll_target_ws(port: u16, child: &mut Child, game_id: &str) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| format!("Could not create the debug client: {e}"))?;
    loop {
        if cancel_requested(game_id) {
            return Err(CANCELLED_ERR.to_string());
        }
        if let Some(status) = child_exited(child) {
            return Err(format!("headless Chromium exited early ({status})"));
        }
        if Instant::now() >= deadline {
            return Err("headless Chromium did not start debugging in time".to_string());
        }
        if let Ok(response) = client.get(format!("http://127.0.0.1:{port}/json/list")).send() {
            if response.status().is_success() {
                if let Ok(Value::Array(targets)) = response.json::<Value>() {
                    for target in &targets {
                        if target.get("type").and_then(Value::as_str) == Some("page") {
                            if let Some(ws) = target.get("webSocketDebuggerUrl").and_then(Value::as_str) {
                                return Ok(ws.to_string());
                            }
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[derive(Default)]
struct NetState {
    active: HashSet<String>,
    bytes: u64,
    last_activity: Option<Instant>,
}

impl NetState {
    fn new() -> Self {
        Self {
            active: HashSet::new(),
            bytes: 0,
            last_activity: Some(Instant::now()),
        }
    }

    fn touch(&mut self) {
        self.last_activity = Some(Instant::now());
    }

    fn idle_for(&self) -> Duration {
        self.last_activity
            .map(|t| t.elapsed())
            .unwrap_or_else(|| Duration::from_secs(0))
    }
}

fn handle_net_event(msg: &Value, net: &mut NetState) {
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = match msg.get("params") {
        Some(params) => params,
        None => return,
    };
    let request_id = params.get("requestId").and_then(Value::as_str).unwrap_or("");
    match method {
        "Network.requestWillBeSent" => {
            if !request_id.is_empty() {
                net.active.insert(request_id.to_string());
            }
            net.touch();
        }
        "Network.loadingFinished" => {
            net.active.remove(request_id);
            net.bytes += params
                .get("encodedDataLength")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            net.touch();
        }
        "Network.loadingFailed" => {
            net.active.remove(request_id);
            net.touch();
        }
        _ => {}
    }
}

const EVAL_EXPR: &str = r#"(() => {
  const t = (document.body && document.body.innerText) || '';
  let pct = null;
  const consider = v => { if (isFinite(v) && v >= 0 && v <= 100 && (pct === null || v > pct)) pct = v; };
  document.querySelectorAll('progress,[role=progressbar]').forEach(e => {
    const mx = parseFloat(e.getAttribute('aria-valuemax')) || 100;
    const cur = parseFloat(e.getAttribute('aria-valuenow'));
    const val = isFinite(cur) ? cur : parseFloat(e.value);
    if (isFinite(val)) consider(val / mx * 100);
  });
  document.querySelectorAll('div,span,p').forEach(e => {
    const c = ((e.id || '') + ' ' + (typeof e.className === 'string' ? e.className : '')).toLowerCase();
    if (!/(progress|loading|download|asset)/.test(c)) return;
    const label = (e.innerText || '').slice(0, 400);
    const m = /(\d{1,3}(?:\.\d+)?)\s*%/.exec(label);
    if (m) consider(parseFloat(m[1]));
    const inline = e.style && e.style.width;
    if (typeof inline !== 'string' || !inline.trim().endsWith('%')) return;
    if (!/(progress|fill|percent|percentage|meter|bar)/.test(c)) return;
    if (/(container|wrapper|screen|overlay|panel|dialog|modal|root)/.test(c) && !/(progress|fill)/.test(c)) return;
    consider(parseFloat(inline));
  });
  const kw = /(download|loading|load|asset|unpack|install)[^\n%]{0,80}?(\d{1,3}(?:\.\d+)?)\s*%/i.exec(t);
  if (kw) consider(parseFloat(kw[2]));
  return JSON.stringify({ pct: pct, text: t.slice(0, 4000) });
})()"#;

fn text_has_loading(text: &str, pct: Option<f64>) -> bool {
    let lower = text.to_lowercase();
    let keyword = ["download", "loading", "please wait", "unpack", "installing"]
        .iter()
        .any(|k| lower.contains(k));
    if !keyword {
        return false;
    }
    match pct {
        Some(p) => p < 100.0,
        None => lower.contains('%') || lower.contains("download") || lower.contains("loading"),
    }
}

fn monitor(
    app: Option<&AppHandle>,
    game: &InstalledGame,
    child: &mut Child,
    port: u16,
    launch_url: &str,
) -> Result<(), String> {
    let ws_url = poll_target_ws(port, child, &game.entry.id)?;
    let mut cdp = Cdp::connect(&ws_url)?;
    let mut net = NetState::new();
    let _ = cdp.call("Network.enable", json!({}), &mut net, child);
    let _ = cdp.call("Runtime.enable", json!({}), &mut net, child);
    let _ = cdp.call("Page.enable", json!({}), &mut net, child);
    // Navigate once more now that Network events are being tracked. The
    // first navigation started before we connected, so requests already in
    // flight would otherwise never appear in `active` and an in-progress
    // download could look idle after the minimum runtime.
    let _ = cdp.call("Page.navigate", json!({ "url": launch_url }), &mut net, child);

    let started_at = Instant::now();
    let mut last_eval = Instant::now() - Duration::from_secs(2);
    loop {
        if cancel_requested(&game.entry.id) {
            return Err(CANCELLED_ERR.to_string());
        }
        if let Some(status) = child_exited(child) {
            return Err(format!("headless Chromium exited early ({status})"));
        }
        if started_at.elapsed() >= OVERALL_TIMEOUT {
            return Err(format!(
                "timed out after {} minutes",
                OVERALL_TIMEOUT.as_secs() / 60
            ));
        }
        // Drain DevTools events briefly so network counters stay current.
        match cdp.poll(&mut net) {
            Ok(_) => {}
            Err(err) => return Err(format!("debug connection lost: {err}")),
        }
        if last_eval.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        last_eval = Instant::now();
        let value = match cdp.call(
            "Runtime.evaluate",
            json!({ "expression": EVAL_EXPR, "returnByValue": true }),
            &mut net,
            child,
        ) {
            Ok(value) => value,
            Err(_) => {
                // A navigation can destroy the execution context mid-call;
                // keep watching and try again on the next tick.
                std::thread::sleep(Duration::from_millis(300));
                continue;
            }
        };
        let (pct, text) = parse_eval_value(&value);
        if let Some(p) = pct {
            if p >= 100.0 {
                return Ok(());
            }
        }
        let loading = text_has_loading(&text, pct);
        let idle = net.active.is_empty();
        let since_activity = net.idle_for();
        emit(
            app,
            game,
            "downloading",
            pct.map(|p| p as u64).unwrap_or(net.bytes),
            pct.map(|_| 100),
            match pct {
                Some(p) => format!("Downloading {} assets: {}%", game.entry.name, p as u64),
                None => format!("Downloading {} assets…", game.entry.name),
            },
        );
        if idle
            && !loading
            && started_at.elapsed() >= MIN_RUNTIME
            && since_activity >= IDLE_DONE
        {
            return Ok(());
        }
        if idle
            && loading
            && pct.map(|p| p < 100.0).unwrap_or(true)
            && since_activity >= STALL_AFTER
        {
            return Err("the loading screen stalled without downloading".to_string());
        }
    }
}

fn parse_eval_value(value: &Value) -> (Option<f64>, String) {
    let payload = value
        .get("result")
        .and_then(|r| r.get("result"))
        .and_then(|r| r.get("value"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if payload.is_empty() {
        return (None, String::new());
    }
    let Ok(parsed) = serde_json::from_str::<Value>(payload) else {
        return (None, String::new());
    };
    let pct = parsed.get("pct").and_then(Value::as_f64);
    let text = parsed.get("text").and_then(Value::as_str).unwrap_or("").to_string();
    (pct, text)
}

/* --------------------------- minimal CDP client --------------------------- */

struct Cdp {
    ws: Ws,
    next_id: u64,
}

impl Cdp {
    fn connect(url: &str) -> Result<Self, String> {
        Ok(Self { ws: Ws::connect(url)?, next_id: 0 })
    }

    fn call(&mut self, method: &str, params: Value, net: &mut NetState, child: &mut Child) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let request = json!({ "id": id, "method": method, "params": params });
        self.ws.send_text(&request.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if child_exited(child).is_some() {
                return Err("headless Chromium exited while waiting for a debug response".to_string());
            }
            if Instant::now() >= deadline {
                return Err(format!("debug call timed out: {method}"));
            }
            match self.ws.read_message()? {
                Some(msg) => {
                    if msg.get("id").and_then(Value::as_u64) == Some(id) {
                        if let Some(err) = msg.get("error") {
                            return Err(format!("debug call {method} failed: {err}"));
                        }
                        return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
                    }
                    handle_net_event(&msg, net);
                }
                None => continue,
            }
        }
    }

    fn poll(&mut self, net: &mut NetState) -> Result<(), String> {
        match self.ws.read_message()? {
            Some(msg) => {
                handle_net_event(&msg, net);
                Ok(())
            }
            None => Ok(()),
        }
    }
}

/* --------------------- minimal WebSocket client (RFC6455) --------------------- */

struct Ws {
    stream: TcpStream,
    pending: Vec<u8>,
    fragments: Vec<u8>,
}

impl Ws {
    fn connect(url: &str) -> Result<Self, String> {
        let rest = url
            .strip_prefix("ws://")
            .ok_or_else(|| format!("Unsupported debug URL: {url}"))?;
        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let mut stream = TcpStream::connect(host_port)
            .map_err(|e| format!("Could not connect to headless Chromium: {e}"))?;
        stream
            .set_read_timeout(Some(Duration::from_millis(250)))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .map_err(|e| e.to_string())?;
        let _ = stream.set_nodelay(true);
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|e| format!("Could not handshake with headless Chromium: {e}"))?;
        let mut ws = Ws { stream, pending: Vec::new(), fragments: Vec::new() };
        // Read the 101 response headers.
        let mut header_end = None;
        let deadline = Instant::now() + Duration::from_secs(10);
        while header_end.is_none() {
            if Instant::now() >= deadline {
                return Err("Handshake with headless Chromium timed out".to_string());
            }
            ws.fill()?;
            header_end = ws.pending.windows(4).position(|w| w == b"\r\n\r\n");
        }
        let header_end = header_end.unwrap();
        let header = String::from_utf8_lossy(&ws.pending[..header_end]).to_string();
        if !header.contains("101") {
            return Err(format!("Headless Chromium refused the debug connection: {header}"));
        }
        ws.pending.drain(..header_end + 4);
        Ok(ws)
    }

    /// Read more bytes into `pending`. `Ok(true)` means bytes arrived,
    /// `Ok(false)` means the read timed out with nothing new; closed or
    /// broken connections are errors.
    fn fill(&mut self) -> Result<bool, String> {
        let mut buf = [0u8; 8192];
        match self.stream.read(&mut buf) {
            Ok(0) => Err("closed".to_string()),
            Ok(n) => {
                self.pending.extend_from_slice(&buf[..n]);
                Ok(true)
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock || err.kind() == std::io::ErrorKind::TimedOut => Ok(false),
            Err(err) => Err(err.to_string()),
        }
    }

    /// Wait until `pending` holds at least `n` bytes. Returns false on a
    /// read timeout, leaving whatever was already buffered intact so a
    /// partially received frame is never lost.
    fn wait_for(&mut self, n: usize) -> Result<bool, String> {
        while self.pending.len() < n {
            if !self.fill()? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut frame = Vec::new();
        frame.push(0x80 | opcode);
        let mask = [0x37_u8, 0xfa, 0x21, 0x3d];
        let masked_len = payload.len() | 0x80;
        if payload.len() < 126 {
            frame.push(masked_len as u8);
        } else if payload.len() <= 0xffff {
            frame.push((126 | 0x80) as u8);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push((127 | 0x80) as u8);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, byte) in payload.iter().enumerate() {
            frame.push(byte ^ mask[i % 4]);
        }
        self.stream
            .write_all(&frame)
            .map_err(|e| format!("Could not send to headless Chromium: {e}"))
    }

    fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(1, text.as_bytes())
    }

    /// Next complete text message, or Ok(None) when nothing arrived within
    /// one read timeout (callers check the child process and retry).
    fn read_message(&mut self) -> Result<Option<Value>, String> {
        loop {
            if !self.wait_for(2)? {
                return Ok(None);
            }
            let b0 = self.pending[0];
            let b1 = self.pending[1];
            let fin = b0 & 0x80 != 0;
            let opcode = b0 & 0x0f;
            let masked = b1 & 0x80 != 0;
            let len7 = (b1 & 0x7f) as u64;
            let (header_len, payload_len) = if len7 == 126 {
                if !self.wait_for(4)? {
                    return Ok(None);
                }
                let len = u16::from_be_bytes([self.pending[2], self.pending[3]]) as u64;
                (4usize, len)
            } else if len7 == 127 {
                if !self.wait_for(10)? {
                    return Ok(None);
                }
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(&self.pending[2..10]);
                (10usize, u64::from_be_bytes(bytes))
            } else {
                (2usize, len7)
            };
            let mask_len = if masked { 4usize } else { 0usize };
            if payload_len > 64 * 1024 * 1024 {
                return Err("Debug message too large".to_string());
            }
            let total = header_len
                .saturating_add(mask_len)
                .saturating_add(payload_len as usize);
            if !self.wait_for(total)? {
                return Ok(None);
            }
            let frame: Vec<u8> = self.pending.drain(..total).collect();
            let mut payload = frame[header_len + mask_len..].to_vec();
            if masked {
                let mask_key = &frame[header_len..header_len + 4];
                for (i, byte) in payload.iter_mut().enumerate() {
                    *byte ^= mask_key[i % 4];
                }
            }
            match opcode {
                9 => {
                    self.send_frame(10, &payload)?;
                }
                8 => return Err("closed".to_string()),
                10 => {}
                1 | 2 | 0 => {
                    if opcode == 1 || opcode == 2 {
                        self.fragments.clear();
                    }
                    self.fragments.extend_from_slice(&payload);
                    if fin {
                        let text = String::from_utf8_lossy(&self.fragments).to_string();
                        self.fragments.clear();
                        return Ok(Some(
                            serde_json::from_str(&text)
                                .map_err(|e| format!("Bad debug message: {e}"))?,
                        ));
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_round_trips_and_requires_matching_url() {
        let dir = std::env::temp_dir().join(format!("wgs-assets-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_prefetched(&dir, "https://example.com/game"));
        write_marker(&dir, "https://example.com/game").unwrap();
        assert!(is_prefetched(&dir, "https://example.com/game"));
        assert!(!is_prefetched(&dir, "https://example.com/other"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_marker_expires_after_ttl() {
        let dir = std::env::temp_dir().join(format!("wgs-assets-fail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_failed_marker(&dir, "https://example.com/game", "boom");
        assert!(failed_recently(&dir, "https://example.com/game"));
        clear_failed_marker(&dir);
        assert!(!failed_recently(&dir, "https://example.com/game"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loading_text_detection() {
        assert!(text_has_loading("Downloading assets... 45%", Some(45.0)));
        assert!(!text_has_loading("Downloading assets... 100%", Some(100.0)));
        assert!(text_has_loading("Loading assets, please wait", None));
        assert!(!text_has_loading("Play Game - Settings - Credits", None));
    }

    #[test]
    fn stale_lock_is_stolen_and_released_on_drop() {
        let dir = std::env::temp_dir().join(format!("wgs-assets-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stale = format!(
            "{}:{}\n",
            std::process::id(),
            util::now_unix().saturating_sub(LOCK_STALE_SECS + 5)
        );
        std::fs::write(dir.join(LOCK_FILE), stale).unwrap();
        let guard = LockGuard::acquire(&dir).unwrap();
        let text = std::fs::read_to_string(dir.join(LOCK_FILE)).unwrap();
        assert!(text.starts_with(&format!("{}:", std::process::id())));
        drop(guard);
        assert!(!dir.join(LOCK_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn eval_payload_parses() {
        let value = json!({
            "result": { "result": { "value": "{\"pct\":42,\"text\":\"Downloading 42%\"}" } }
        });
        let (pct, text) = parse_eval_value(&value);
        assert_eq!(pct, Some(42.0));
        assert_eq!(text, "Downloading 42%");
        assert_eq!(parse_eval_value(&json!({})), (None, String::new()));
    }
}
