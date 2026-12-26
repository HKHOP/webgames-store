#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(unused_imports, dead_code))]
use crate::util;
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
const APP_ID: &str = "com.hkhop.webgamesstore";
#[cfg(target_os = "linux")]
const APP_ICONS: &[(&str, &[u8])] = &[
    ("32x32", include_bytes!("../icons/32x32.png")),
    ("64x64", include_bytes!("../icons/64x64.png")),
    ("128x128", include_bytes!("../icons/128x128.png")),
    ("256x256", include_bytes!("../icons/128x128@2x.png")),
    ("512x512", include_bytes!("../icons/icon.png")),
];
const SHIM_MARKER: &str = "Managed by WebGames Store";
#[cfg(target_os = "linux")]
const PROFILE_MARKER: &str = "# Added by WebGames Store";

/// Make the `webgames-store` command available on PATH and register the app
/// for the desktop environment. On Linux, an AppImage installs itself to a
/// stable location and the wrapper points at that copy. Shortcuts can then
/// call `webgames-store` instead of embedding the executable path, and running
/// a new AppImage replaces the installed copy.
pub fn register_cli() {
    #[cfg(target_os = "linux")]
    {
        if let Err(err) = register_linux() {
            util::log_launch_error("integration", &err);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Err(err) = register_windows() {
            util::log_launch_error("integration", &err);
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = SHIM_MARKER;
    }
}

/// Write `content` to `path` atomically, but only if the contents differ.
fn write_if_changed(path: &Path, content: &[u8]) -> Result<bool, String> {
    if let Ok(existing) = fs::read(path) {
        if existing == content {
            return Ok(false);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("tmp-wgs");
    fs::write(&tmp, content).map_err(|e| format!("Could not write {}: {e}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        // Windows rename cannot replace an existing file; fall back to direct write.
        fs::write(path, content)
            .map_err(|e| format!("Could not write {}: {err} ({e})", path.display()))?;
    }
    Ok(true)
}

#[cfg(target_os = "linux")]
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Resolve the executable path to re-invoke for detached helper launches.
/// On Linux AppImage runs, prefer the outer AppImage file instead of the
/// temporary FUSE mount path so the child survives after the parent exits.
pub fn self_command_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not find the store executable: {e}"))?;
    #[cfg(target_os = "linux")]
    if let Some(appimage) = running_appimage(&exe) {
        return Ok(appimage);
    }
    Ok(exe)
}

#[cfg(target_os = "linux")]
fn running_appimage(exe: &Path) -> Option<PathBuf> {
    // Only trust `$APPIMAGE` when this process really is running from the
    // AppImage's mount (APPDIR). Otherwise a shell started inside some other
    // AppImage would leak its `$APPIMAGE` variable into a plain binary run.
    let appimage = std::env::var_os("APPIMAGE")?;
    let appdir = std::env::var_os("APPDIR")?;
    let appimage = PathBuf::from(appimage);
    if appimage.as_os_str().is_empty() {
        return None;
    }
    let appdir = PathBuf::from(appdir);
    let inside = exe.starts_with(&appdir)
        || fs::canonicalize(&appdir)
            .map(|dir| exe.starts_with(dir))
            .unwrap_or(false);
    if !inside {
        return None;
    }
    Some(fs::canonicalize(&appimage).unwrap_or(appimage))
}

/// Install the AppImage that is currently running to a stable location so the
/// wrapper/desktop entry keep working even if the downloaded/original file is
/// moved or deleted. Running a newer AppImage replaces this copy.
#[cfg(target_os = "linux")]
fn install_appimage(home: &Path, running: &Path) -> Result<PathBuf, String> {
    let dir = home.join("Applications");
    let installed = dir.join("WebGames_Store.AppImage");
    let same_file = fs::canonicalize(&installed)
        .map(|path| path == running)
        .unwrap_or(false);
    if same_file {
        return Ok(installed);
    }
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let tmp = dir.join(".WebGames_Store.AppImage.tmp-wgs");
    fs::copy(running, &tmp)
        .map_err(|e| format!("Could not copy AppImage to {}: {e}", tmp.display()))?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("Could not make {} executable: {e}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, &installed) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Could not install {}: {err}", installed.display()));
    }
    Ok(installed)
}

#[cfg(target_os = "linux")]
fn ensure_local_bin_in_path(home: &Path, local_bin: &Path) {
    let already_in_path = std::env::var_os("PATH")
        .map(|value| std::env::split_paths(&value).any(|entry| entry == local_bin))
        .unwrap_or(false);
    if already_in_path {
        return;
    }
    // Only touch files that already exist so we do not create unexpected dotfiles.
    for name in [".profile", ".bashrc", ".zshrc"] {
        let path = home.join(name);
        let Ok(existing) = fs::read_to_string(&path) else {
            continue;
        };
        if existing.contains(PROFILE_MARKER) {
            continue;
        }
        let block = format!(
            "\n{marker}\ncase \":$PATH:\" in *\":$HOME/.local/bin:\"*) ;; *) export PATH=\"$HOME/.local/bin:$PATH\" ;; esac\n",
            marker = PROFILE_MARKER
        );
        let mut updated = existing;
        if !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(&block);
        let _ = fs::write(&path, updated);
    }
}

#[cfg(target_os = "linux")]
fn register_linux() -> Result<(), String> {
    let home =
        dirs::home_dir().ok_or_else(|| "Could not determine the home directory".to_string())?;
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not determine the application executable: {e}"))?;
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    let target = match running_appimage(&exe) {
        Some(appimage) => match install_appimage(&home, &appimage) {
            Ok(installed) => installed,
            Err(err) => {
                // Fall back to the running AppImage if copying fails.
                util::log_launch_error("integration", &err);
                appimage
            }
        },
        None => exe,
    };
    let target_str = target.to_string_lossy().to_string();

    // 1. `webgames-store` wrapper in ~/.local/bin so shortcuts can call the
    //    command by name regardless of where the AppImage/binary lives.
    let local_bin = home.join(".local").join("bin");
    let wrapper_path = local_bin.join("webgames-store");
    let wrapper = format!(
        "#!/bin/sh\n# {SHIM_MARKER}\nexec {} \"$@\"\n",
        sh_quote(&target_str)
    );
    let changed = write_if_changed(&wrapper_path, wrapper.as_bytes())?;
    if changed {
        set_executable(&wrapper_path)?;
    } else {
        ensure_executable(&wrapper_path);
    }
    ensure_local_bin_in_path(&home, &local_bin);

    // 2. App menu entry + icon (AppImage desktop integration without root).
    //    The desktop file basename and StartupWMClass match the GTK
    //    application id (`com.hkhop.webgamesstore`), which is what Wayland
    //    compositors use to attach the icon and group windows in the taskbar.
    let data_dir = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| home.join(".local").join("share"));
    let hicolor = data_dir.join("icons").join("hicolor");
    let mut changed = false;
    for (size, png) in APP_ICONS {
        let icon_dir = hicolor.join(size).join("apps");
        changed |= write_if_changed(&icon_dir.join(format!("{APP_ID}.png")), png)?;
    }
    let desktop_dir = data_dir.join("applications");
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName=WebGames Store\nComment=A store for web-based games\nExec=webgames-store\nIcon={APP_ID}\nTerminal=false\nCategories=Game;Network;\nKeywords=games;store;webgames;\nStartupWMClass={APP_ID}\n"
    );
    let desktop_path = desktop_dir.join(format!("{APP_ID}.desktop"));
    if write_if_changed(&desktop_path, desktop.as_bytes())? {
        set_executable(&desktop_path)?;
        changed = true;
    }
    let user_desktop = dirs::desktop_dir()
        .or_else(|| {
            let fallback = home.join("Desktop");
            fallback.is_dir().then_some(fallback)
        })
        .filter(|dir| dir.is_dir());
    if let Some(user_desktop) = user_desktop {
        let shortcut = user_desktop.join("WebGames Store.desktop");
        if write_if_changed(&shortcut, desktop.as_bytes())? {
            set_executable(&shortcut)?;
            changed = true;
        }
    }
    // Remove files written by earlier versions so only one menu entry and
    // icon name are registered.
    if fs::remove_file(desktop_dir.join("webgames-store.desktop")).is_ok() {
        changed = true;
    }
    for size in [
        "16x16", "24x24", "32x32", "48x48", "64x64", "128x128", "256x256", "512x512",
    ] {
        if fs::remove_file(hicolor.join(size).join("apps").join("webgames-store.png")).is_ok() {
            changed = true;
        }
    }
    if changed {
        refresh_linux_caches(&hicolor);
    }

    Ok(())
}

#[cfg(target_os = "linux")]
fn refresh_linux_caches(hicolor: &Path) {
    use std::process::{Command, Stdio};
    // Drop a potentially stale GTK icon cache, then let GTK/KDE refresh so
    // the launcher and taskbar show the new icon immediately.
    let _ = fs::remove_file(hicolor.join("icon-theme.cache"));
    let _ = Command::new("kbuildsycoca6")
        .arg("--noincremental")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Some(dir) = hicolor.to_str() {
        let _ = Command::new("gtk-update-icon-cache")
            .arg("-f")
            .arg("-t")
            .arg("-q")
            .arg(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(target_os = "linux")]
fn set_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("Could not make {} executable: {e}", path.display()))
}

#[cfg(target_os = "linux")]
fn ensure_executable(path: &Path) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    use std::os::unix::fs::PermissionsExt;
    if meta.permissions().mode() & 0o111 != 0o111 {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
    }
}

#[cfg(target_os = "windows")]
fn register_windows() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not determine the application executable: {e}"))?;
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    // `%LOCALAPPDATA%\Microsoft\WindowsApps` is on the user PATH by default on
    // Windows 10/11, so a small shim there makes `webgames-store` available
    // even without the installer (and is rewritten if the exe is moved).
    let Ok(local_app_data) = std::env::var("LOCALAPPDATA") else {
        return Err("LOCALAPPDATA is not set".to_string());
    };
    let shim_dir = PathBuf::from(local_app_data)
        .join("Microsoft")
        .join("WindowsApps");
    let shim_path = shim_dir.join("webgames-store.cmd");
    let shim = format!(
        "@echo off\r\nrem {SHIM_MARKER}\r\n\"{}\" %*\r\n",
        exe.to_string_lossy()
    );
    write_if_changed(&shim_path, shim.as_bytes())?;
    Ok(())
}
