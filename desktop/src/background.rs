//! Background downloading for the desktop store.
//!
//! When the store window is closed while a download is still running (an
//! install, runtime/extension update, store update, or a background asset
//! pre-download), the window is hidden instead of exiting the process. Once
//! the last download finishes the app exits on its own — unless the window
//! was reopened in the meantime. A second launch of the app signals the
//! running instance over a loopback socket to show its hidden window again
//! and exits immediately, so there is never more than one store process.

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod imp {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;
    use tauri::{AppHandle, CloseRequestApi, ExitRequestApi, Manager};

    /// Small grace period before auto-closing after the last download ends,
    /// so one task handing off to the next (install → asset pre-download,
    /// runtime → extensions) never exits between phases.
    const EXIT_GRACE: Duration = Duration::from_millis(1200);

    struct State {
        app: Option<AppHandle>,
        /// The window was hidden because the user closed it during downloads.
        background: bool,
        exit_scheduled: bool,
        generation: u64,
    }

    static STATE: Mutex<State> = Mutex::new(State {
        app: None,
        background: false,
        exit_scheduled: false,
        generation: 0,
    });

    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    static PENDING_SHOW: AtomicBool = AtomicBool::new(false);

    /// RAII marker for one active download. Dropping the last guard triggers
    /// the background auto-exit check.
    pub struct DownloadGuard {
        _private: (),
    }

    impl Drop for DownloadGuard {
        fn drop(&mut self) {
            let previous = ACTIVE.fetch_sub(1, Ordering::SeqCst);
            if previous <= 1 {
                ACTIVE.store(0, Ordering::SeqCst);
                on_all_downloads_finished();
            }
        }
    }

    pub fn begin_download() -> DownloadGuard {
        ACTIVE.fetch_add(1, Ordering::SeqCst);
        let mut state = STATE.lock().unwrap_or_else(|p| p.into_inner());
        if state.exit_scheduled {
            state.exit_scheduled = false;
            state.generation = state.generation.wrapping_add(1);
        }
        DownloadGuard { _private: () }
    }

    pub fn has_active_downloads() -> bool {
        ACTIVE.load(Ordering::SeqCst) > 0
    }

    pub fn install(app: &AppHandle) {
        {
            let mut state = STATE.lock().unwrap_or_else(|p| p.into_inner());
            state.app = Some(app.clone());
        }
        if PENDING_SHOW.swap(false, Ordering::SeqCst) {
            show_window(app);
        }
    }

    fn on_all_downloads_finished() {
        let mut state = STATE.lock().unwrap_or_else(|p| p.into_inner());
        if !state.background || state.exit_scheduled {
            return;
        }
        let Some(app) = state.app.clone() else {
            return;
        };
        state.exit_scheduled = true;
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        drop(state);
        std::thread::spawn(move || {
            std::thread::sleep(EXIT_GRACE);
            let mut state = STATE.lock().unwrap_or_else(|p| p.into_inner());
            if state.generation != generation {
                return;
            }
            if state.background
                && state.exit_scheduled
                && ACTIVE.load(Ordering::SeqCst) == 0
            {
                state.background = false;
                state.exit_scheduled = false;
                let app = state.app.clone().unwrap_or(app);
                drop(state);
                app.exit(0);
            } else {
                state.exit_scheduled = false;
            }
        });
    }

    /// Hide the main window when it is closed while downloads are active.
    pub fn handle_close_requested(window: &tauri::Window, api: &CloseRequestApi) {
        if !has_active_downloads() {
            return;
        }
        api.prevent_close();
        {
            let mut state = STATE.lock().unwrap_or_else(|p| p.into_inner());
            state.background = true;
            state.exit_scheduled = false;
            state.generation = state.generation.wrapping_add(1);
        }
        let _ = window.hide();
    }

    fn handle_exit_requested(app: &AppHandle, api: &ExitRequestApi) {
        if !has_active_downloads() {
            return;
        }
        api.prevent_exit();
        {
            let mut state = STATE.lock().unwrap_or_else(|p| p.into_inner());
            state.background = true;
            state.exit_scheduled = false;
            state.generation = state.generation.wrapping_add(1);
        }
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.hide();
        }
    }

    /// Show and focus the main window, cancelling any pending auto-exit.
    pub fn show_window(app: &AppHandle) {
        {
            let mut state = STATE.lock().unwrap_or_else(|p| p.into_inner());
            state.background = false;
            state.exit_scheduled = false;
            state.generation = state.generation.wrapping_add(1);
        }
        let app_for_main = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(window) = app_for_main.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
            }
            // `show` is queued to the GTK/Win32 event loop, so focusing from
            // the same task can be ignored while the window still reports
            // hidden. Ask for focus once the show request has been applied.
            let app_for_focus = app_for_main.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                let app_for_focus_inner = app_for_focus.clone();
                let _ = app_for_focus.run_on_main_thread(move || {
                    if let Some(window) = app_for_focus_inner.get_webview_window("main") {
                        let _ = window.set_focus();
                    }
                });
            });
        });
    }

    pub fn handle_run_event(app: &AppHandle, event: tauri::RunEvent) {
        match event {
            // Do NOT react to RunEvent::Ready here: on Linux GTK forwards a
            // second launch's activation as another Ready, and Tauri runs its
            // setup again before invoking this callback, which panics with a
            // duplicate `main` webview. Reopening is handled by our own
            // loopback single-instance channel instead.
            tauri::RunEvent::ExitRequested { code: None, api, .. } => {
                handle_exit_requested(app, &api);
            }
            tauri::RunEvent::Exit => cleanup_instance_file(),
            _ => {}
        }
    }

    /* ------------------------- single-instance IPC ------------------------- */

    fn instance_file() -> Option<PathBuf> {
        crate::util::app_data_dir()
            .ok()
            .map(|dir| dir.join("store-instance.json"))
    }

    fn notify_show_once(port: u16) -> bool {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(400))
        else {
            return false;
        };
        let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
        let _ = stream.set_read_timeout(Some(Duration::from_millis(700)));
        if stream.write_all(b"SHOW\n").is_err() {
            return false;
        }
        let mut response = Vec::new();
        let mut chunk = [0u8; 16];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    response.extend_from_slice(&chunk[..n]);
                    if response.windows(2).any(|w| w == b"OK") || response.len() >= 8 {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        response.starts_with(b"OK")
    }

    fn notify_show(port: u16) -> bool {
        for attempt in 0..3 {
            if notify_show_once(port) {
                return true;
            }
            if attempt < 2 {
                std::thread::sleep(Duration::from_millis(120));
            }
        }
        false
    }

    /// Returns true for the primary instance (which keeps running and listens
    /// for later launches), false when an existing instance was told to show
    /// its window and this process should exit.
    pub fn claim_or_notify() -> bool {
        let Some(path) = instance_file() else {
            return true;
        };
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(port) = value
                    .get("port")
                    .and_then(|p| p.as_u64())
                    .and_then(|p| u16::try_from(p).ok())
                {
                    if notify_show(port) {
                        return false;
                    }
                }
            }
        }

        let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
            return true;
        };
        let Ok(addr) = listener.local_addr() else {
            return true;
        };
        let payload = serde_json::json!({
            "pid": std::process::id(),
            "port": addr.port(),
        })
        .to_string();
        let tmp = path.with_extension("tmp-wgs");
        if fs::write(&tmp, &payload).is_ok() {
            if fs::rename(&tmp, &path).is_err() {
                let _ = fs::remove_file(&tmp);
                let _ = fs::write(&path, &payload);
            }
        } else {
            let _ = fs::write(&path, &payload);
        }

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                let mut request = Vec::new();
                let mut chunk = [0u8; 16];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            request.extend_from_slice(&chunk[..n]);
                            if request.contains(&b'\n') || request.len() >= 16 {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let trimmed = request.strip_suffix(b"\n").unwrap_or(&request);
                if trimmed == b"SHOW" {
                    let _ = stream.write_all(b"OK\n");
                    // Drop the state lock before showing: `show_window` also
                    // locks STATE, and keeping the guard from an `if let`
                    // scrutinee alive here would deadlock this listener
                    // thread (and leave the store impossible to reopen).
                    let app = {
                        let state = STATE.lock().unwrap_or_else(|p| p.into_inner());
                        state.app.clone()
                    };
                    if let Some(app) = app {
                        show_window(&app);
                    } else {
                        PENDING_SHOW.store(true, Ordering::SeqCst);
                    }
                }
            }
        });
        true
    }

    fn cleanup_instance_file() {
        let Some(path) = instance_file() else {
            return;
        };
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                if value.get("pid").and_then(|p| p.as_u64()) != Some(std::process::id() as u64) {
                    return;
                }
            }
        }
        let _ = fs::remove_file(&path);
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
mod imp {
    use tauri::AppHandle;

    pub struct DownloadGuard;

    pub fn begin_download() -> DownloadGuard {
        DownloadGuard
    }

    pub fn has_active_downloads() -> bool {
        false
    }

    pub fn install(_app: &AppHandle) {}

    pub fn handle_run_event(_app: &AppHandle, _event: tauri::RunEvent) {}
}

#[allow(unused_imports)]
pub use imp::{begin_download, has_active_downloads, handle_run_event, install, DownloadGuard};

#[cfg(not(any(target_os = "ios", target_os = "android")))]
#[allow(unused_imports)]
pub use imp::{claim_or_notify, handle_close_requested, show_window};
