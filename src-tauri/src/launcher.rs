use crate::games;
use crate::runtime;
#[cfg(target_os = "linux")]
use crate::shortcuts;
use crate::util;
use std::path::{Path, PathBuf};
use std::process::Command;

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

pub fn launch_installed_game(id: &str) -> Result<(), String> {
    let Some(game) = games::find_installed(id)? else {
        return Err(format!("Game '{id}' is not installed."));
    };
    let dir = games::game_dir(&game)?;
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
        if let Err(err) = shortcuts::create_shortcuts(&game, icon.as_deref()) {
            util::log_launch_error(id, &format!("Could not refresh shortcuts: {err}"));
        }
    }

    let mut cmd = Command::new(&exe);
    cmd.arg(format!("--app={}", game.entry.url));
    cmd.arg(format!("--user-data-dir={}", profile.to_string_lossy()));
    if game.entry.block_ads {
        match crate::adblock::ensure_installed() {
            Ok(Some(extension)) => {
                cmd.arg(format!("--load-extension={}", extension.to_string_lossy()));
            }
            Ok(None) => util::log_launch_error(
                id,
                "Ad blocking is enabled for this game, but the bundled uBlock Origin Lite files are unavailable.",
            ),
            Err(err) => util::log_launch_error(id, &format!("Could not prepare uBlock Origin Lite: {err}")),
        }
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
        cmd.arg(format!("--class={}", util::wayland_app_id(&game.entry.url)));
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
    std::thread::spawn(move || {
        let _ = child.wait();
    });

    let mut updated = game.clone();
    updated.last_launched_at = Some(util::now_unix());
    let _ = games::save_installed(&updated);
    Ok(())
}
