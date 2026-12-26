#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(unused_imports, dead_code))]
use crate::games::InstalledGame;
use crate::util;
use std::fs;
use std::path::{Path, PathBuf};

pub fn create_shortcuts(game: &InstalledGame, icon: Option<&Path>) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        create_linux_shortcuts(game, icon)
    }
    #[cfg(target_os = "windows")]
    {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Could not find the store executable: {e}"))?;
        let exe = fs::canonicalize(&exe).unwrap_or(exe);
        create_windows_shortcuts(game, &exe, icon)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (game, icon);
        Ok(())
    }
}

pub fn remove_shortcuts(game: &InstalledGame) {
    #[cfg(target_os = "linux")]
    {
        remove_linux_shortcuts(game);
    }
    #[cfg(target_os = "windows")]
    {
        remove_windows_shortcuts(game);
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = game;
    }
}

#[cfg(target_os = "linux")]
fn desktop_exec_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '`' => out.push_str("\\`"),
            '$' => out.push_str("\\$"),
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(target_os = "linux")]
fn desktop_text(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "")
}

#[cfg(target_os = "linux")]
fn game_app_id(game: &InstalledGame) -> String {
    util::wayland_app_id(&util::game_launch_url(&game.entry))
}

#[cfg(target_os = "linux")]
fn legacy_app_file(game: &InstalledGame) -> Option<PathBuf> {
    let app_id = util::sanitize_filename(&game.entry.id);
    dirs::data_dir().map(|d| {
        d.join("applications")
            .join(format!("webgames-store-{app_id}.desktop"))
    })
}

#[cfg(target_os = "linux")]
fn linux_desktop_paths(game: &InstalledGame) -> (Option<PathBuf>, PathBuf) {
    let file_name = format!("{}.desktop", util::sanitize_filename(&game.entry.name));
    let desktop_file = dirs::desktop_dir()
        .filter(|d| d.is_dir())
        .map(|d| d.join(&file_name));
    let app_id = game_app_id(game);
    let app_file = dirs::data_dir()
        .map(|d| d.join("applications").join(format!("{app_id}.desktop")))
        .unwrap_or_else(|| PathBuf::from(format!("{app_id}.desktop")));
    (desktop_file, app_file)
}

#[cfg(target_os = "linux")]
fn write_linux_desktop(
    path: &Path,
    game: &InstalledGame,
    icon: Option<&Path>,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create shortcut folder: {e}"))?;
    }
    let comment = if game.entry.description.trim().is_empty() {
        format!("Play {} in WebGames Store", game.entry.name)
    } else {
        game.entry.description.clone()
    };
    let comment: String = comment.chars().take(200).collect();
    let app_id = game_app_id(game);
    let mut lines = vec![
        "[Desktop Entry]".to_string(),
        "Type=Application".to_string(),
        format!("Name={}", desktop_text(&game.entry.name)),
        format!("Comment={}", desktop_text(&comment)),
        format!(
            "Exec=webgames-store --launch {}",
            desktop_exec_quote(&game.entry.id)
        ),
        "Terminal=false".to_string(),
        "Categories=Game;".to_string(),
        "StartupNotify=true".to_string(),
        // KWin matches Wayland windows to this entry by app id, which is also
        // the file name, so the game's favicon is used for the window/taskbar.
        format!("StartupWMClass={app_id}"),
    ];
    if let Some(icon_path) = icon {
        lines.push(format!("Icon={}", icon_path.to_string_lossy()));
    }
    lines.push(String::new());
    let content = lines.join("\n");
    if fs::read_to_string(path).ok().as_deref() == Some(content.as_str()) {
        return Ok(());
    }
    fs::write(path, content).map_err(|e| format!("Could not write desktop shortcut: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn create_linux_shortcuts(game: &InstalledGame, icon: Option<&Path>) -> Result<(), String> {
    let mut errors = Vec::new();
    if let Some(legacy) = legacy_app_file(game) {
        let _ = fs::remove_file(legacy);
    }
    let (desktop_file, app_file) = linux_desktop_paths(game);
    if let Some(path) = desktop_file {
        if let Err(e) = write_linux_desktop(&path, game, icon) {
            errors.push(e);
        }
    }
    if let Err(e) = write_linux_desktop(&app_file, game, icon) {
        errors.push(e);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

#[cfg(target_os = "linux")]
fn remove_linux_shortcuts(game: &InstalledGame) {
    let (desktop_file, app_file) = linux_desktop_paths(game);
    if let Some(path) = desktop_file {
        let _ = fs::remove_file(path);
    }
    let _ = fs::remove_file(app_file);
    if let Some(legacy) = legacy_app_file(game) {
        let _ = fs::remove_file(legacy);
    }
}

#[cfg(target_os = "windows")]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(target_os = "windows")]
fn create_lnk(
    link: &Path,
    args: &str,
    workdir: &Path,
    icon_location: &str,
    description: &str,
) -> Result<(), String> {
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create shortcut folder: {e}"))?;
    }
    // Launch through `cmd.exe /c webgames-store ...` so the shortcut relies on
    // the registered `webgames-store` PATH command instead of embedding the
    // app's location. If the app is updated/moved, the shortcut keeps working.
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; $s = $ws.CreateShortcut({}); $s.TargetPath = $env:ComSpec; $s.Arguments = {}; $s.WorkingDirectory = {}; $s.Description = {}; $s.IconLocation = {}; $s.WindowStyle = 7; $s.Save()",
        ps_quote(&link.to_string_lossy()),
        ps_quote(&format!(" /d /c webgames-store {args}")),
        ps_quote(&workdir.to_string_lossy()),
        ps_quote(description),
        ps_quote(icon_location),
    );
    let mut cmd = std::process::Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ]);
    util::hide_console(&mut cmd);
    let output = cmd
        .output()
        .map_err(|e| format!("Could not run PowerShell: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "PowerShell shortcut creation failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn windows_shortcut_paths(game: &InstalledGame) -> (Option<PathBuf>, Option<PathBuf>) {
    let file_name = format!("{}.lnk", util::sanitize_filename(&game.entry.name));
    let desktop = dirs::desktop_dir().map(|d| d.join(&file_name));
    let start_menu = dirs::data_dir().map(|d| {
        d.join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("WebGames Store")
            .join(&file_name)
    });
    (desktop, start_menu)
}

#[cfg(target_os = "windows")]
fn create_windows_shortcuts(
    game: &InstalledGame,
    exe: &Path,
    icon: Option<&Path>,
) -> Result<(), String> {
    let workdir = exe.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let args = format!("--launch \"{}\"", game.entry.id);
    let icon_location = match icon {
        Some(p)
            if p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("ico"))
                .unwrap_or(false) =>
        {
            format!("{},0", p.to_string_lossy())
        }
        _ => format!("{},0", exe.to_string_lossy()),
    };
    let description: String = if game.entry.description.trim().is_empty() {
        format!("Play {}", game.entry.name)
    } else {
        game.entry.description.chars().take(200).collect()
    };
    let (desktop, start_menu) = windows_shortcut_paths(game);
    let mut errors = Vec::new();
    if let Some(link) = desktop {
        if let Err(e) = create_lnk(&link, &args, &workdir, &icon_location, &description) {
            errors.push(e);
        }
    }
    if let Some(link) = start_menu {
        if let Err(e) = create_lnk(&link, &args, &workdir, &icon_location, &description) {
            errors.push(e);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

#[cfg(target_os = "windows")]
fn remove_windows_shortcuts(game: &InstalledGame) {
    let (desktop, start_menu) = windows_shortcut_paths(game);
    if let Some(path) = desktop {
        let _ = fs::remove_file(path);
    }
    if let Some(path) = start_menu {
        let _ = fs::remove_file(&path);
        if let Some(parent) = path.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}
