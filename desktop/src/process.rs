#![cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct ProcessInfo {
    pid: u32,
    exe: Option<PathBuf>,
    cmd: Vec<String>,
}

fn normalize_path(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(target_os = "windows")]
    {
        let text = resolved.to_string_lossy();
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
        PathBuf::from(text.replace('/', "\\").to_ascii_lowercase())
    }
    #[cfg(not(target_os = "windows"))]
    {
        resolved
    }
}

fn process_matches(process: &ProcessInfo, runtime_dir: &Path, profile: &Path) -> bool {
    if let Some(exe) = &process.exe {
        if normalize_path(exe).starts_with(runtime_dir) {
            return true;
        }
    }
    for arg in &process.cmd {
        if let Some(value) = arg.strip_prefix("--user-data-dir=") {
            if normalize_path(Path::new(value)) == profile {
                return true;
            }
        }
    }
    process.cmd.windows(2).any(|pair| {
        pair[0] == "--user-data-dir" && normalize_path(Path::new(&pair[1])) == profile
    })
}

#[cfg(target_os = "linux")]
fn list_processes() -> Vec<ProcessInfo> {
    use std::fs;
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut processes = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let proc_dir = entry.path();
        let exe = fs::read_link(proc_dir.join("exe")).ok();
        let cmd = fs::read(proc_dir.join("cmdline"))
            .map(|bytes| {
                bytes
                    .split(|byte| *byte == 0)
                    .filter(|part| !part.is_empty())
                    .map(|part| String::from_utf8_lossy(part).into_owned())
                    .collect()
            })
            .unwrap_or_default();
        processes.push(ProcessInfo { pid, exe, cmd });
    }
    processes
}

#[cfg(target_os = "windows")]
fn list_processes() -> Vec<ProcessInfo> {
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let mut processes = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return processes;
        }
        let mut entry = PROCESSENTRY32W::default();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let pid = entry.th32ProcessID;
                if pid != 0 {
                    processes.push(ProcessInfo {
                        pid,
                        exe: query_process_exe(pid),
                        cmd: Vec::new(),
                    });
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    processes
}

#[cfg(target_os = "windows")]
unsafe fn query_process_exe(pid: u32) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if handle.is_null() {
        return None;
    }
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len) != 0;
    CloseHandle(handle);
    if ok && len > 0 {
        Some(PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
    } else {
        None
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn list_processes() -> Vec<ProcessInfo> {
    Vec::new()
}

fn matching_pids(runtime_dir: &Path, profile: &Path) -> Vec<u32> {
    let runtime_dir = normalize_path(runtime_dir);
    let profile = normalize_path(profile);
    list_processes()
        .into_iter()
        .filter(|process| process_matches(process, &runtime_dir, &profile))
        .map(|process| process.pid)
        .collect()
}

const PREFETCH_FLAG: &str = "--webgames-store-asset-prefetch";

fn is_asset_prefetch(process: &ProcessInfo) -> bool {
    process.cmd.iter().any(|arg| arg == PREFETCH_FLAG)
}

/// Return the ids of installed games with a Chromium process running from
/// their own runtime folder or profile. Headless asset-prefetch runs are
/// internal background work, not a game window, so they are not reported
/// as a running game (the store keeps Play available; launching waits for
/// the prefetch instead).
pub fn running_ids(targets: &[(String, PathBuf, PathBuf)]) -> Vec<String> {
    let processes = list_processes();
    let mut running = Vec::new();
    for (id, runtime_dir, profile) in targets {
        let runtime_dir = normalize_path(runtime_dir);
        let profile = normalize_path(profile);
        if processes.iter().any(|process| {
            !is_asset_prefetch(process)
                && process_matches(process, &runtime_dir, &profile)
        }) {
            running.push(id.clone());
        }
    }
    running
}

pub fn is_running(runtime_dir: &Path, profile: &Path) -> bool {
    !matching_pids(runtime_dir, profile).is_empty()
}

fn wait_until_stopped(runtime_dir: &Path, profile: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !is_running(runtime_dir, profile) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(target_os = "linux")]
pub fn close_game(runtime_dir: &Path, profile: &Path) -> Result<(), String> {
    const SIGTERM: i32 = 15;
    const SIGKILL: i32 = 9;
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    let pids = matching_pids(runtime_dir, profile);
    if pids.is_empty() {
        return Ok(());
    }
    for pid in &pids {
        if let Ok(pid) = i32::try_from(*pid) {
            unsafe {
                kill(pid, SIGTERM);
            }
        }
    }
    if wait_until_stopped(runtime_dir, profile, Duration::from_millis(1800)) {
        return Ok(());
    }
    for pid in matching_pids(runtime_dir, profile) {
        if let Ok(pid) = i32::try_from(pid) {
            unsafe {
                kill(pid, SIGKILL);
            }
        }
    }
    if wait_until_stopped(runtime_dir, profile, Duration::from_millis(800)) {
        Ok(())
    } else {
        Err("Could not close the running game.".to_string())
    }
}

#[cfg(target_os = "windows")]
fn terminate_process(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, TerminateProcess, PROCESS_TERMINATE,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let ok = TerminateProcess(handle, 1) != 0;
        CloseHandle(handle);
        ok
    }
}

#[cfg(target_os = "windows")]
pub fn close_game(runtime_dir: &Path, profile: &Path) -> Result<(), String> {
    let pids = matching_pids(runtime_dir, profile);
    if pids.is_empty() {
        return Ok(());
    }
    for pid in &pids {
        terminate_process(*pid);
    }
    if wait_until_stopped(runtime_dir, profile, Duration::from_millis(1800)) {
        return Ok(());
    }
    for pid in matching_pids(runtime_dir, profile) {
        terminate_process(pid);
    }
    if wait_until_stopped(runtime_dir, profile, Duration::from_millis(800)) {
        Ok(())
    } else {
        Err("Could not close the running game.".to_string())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn close_game(_runtime_dir: &Path, _profile: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = "/home/test/.local/share/webgames-store/games/Game One/profile";
    const RUNTIME: &str = "/home/test/.local/share/webgames-store/games/Game One/runtime";

    fn info(pid: u32, exe: Option<&str>, cmd: &[&str]) -> ProcessInfo {
        ProcessInfo {
            pid,
            exe: exe.map(PathBuf::from),
            cmd: cmd.iter().map(|arg| arg.to_string()).collect(),
        }
    }

    #[test]
    fn prefetch_flag_is_recognised() {
        assert!(is_asset_prefetch(&info(
            20,
            Some("/home/test/.local/share/webgames-store/games/Game One/runtime/chrome-linux64/chrome"),
            &["chrome", PREFETCH_FLAG]
        )));
        assert!(!is_asset_prefetch(&info(
            21,
            Some("/home/test/.local/share/webgames-store/games/Game One/runtime/chrome-linux64/chrome"),
            &["chrome"]
        )));
    }

    #[test]
    fn matches_processes_from_game_runtime_or_profile() {
        let runtime = normalize_path(Path::new(RUNTIME));
        let profile = normalize_path(Path::new(PROFILE));
        assert!(process_matches(
            &info(
                10,
                Some("/home/test/.local/share/webgames-store/games/Game One/runtime/chrome-linux64/chrome"),
                &[]
            ),
            &runtime,
            &profile
        ));
        assert!(process_matches(
            &info(
                11,
                Some("/usr/bin/other"),
                &[
                    "chrome",
                    "--user-data-dir=/home/test/.local/share/webgames-store/games/Game One/profile"
                ]
            ),
            &runtime,
            &profile
        ));
        assert!(!process_matches(
            &info(
                12,
                Some("/home/test/.local/share/webgames-store/games/Game One/runtime2/chrome-linux64/chrome"),
                &[]
            ),
            &runtime,
            &profile
        ));
        assert!(!process_matches(
            &info(
                13,
                Some("/home/test/.local/share/webgames-store/games/Game Two/runtime/chrome-linux64/chrome"),
                &["chrome", "--user-data-dir=/home/test/.local/share/webgames-store/games/Game Two/profile"]
            ),
            &runtime,
            &profile
        ));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn detects_and_closes_a_process_using_the_game_profile() {
        use std::process::{Command, Stdio};
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "webgames-process-test-{}-{nanos}",
            std::process::id()
        ));
        let profile = base.join("profile");
        let runtime = base.join("runtime");
        std::fs::create_dir_all(&profile).unwrap();
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("read line")
            .arg("--user-data-dir")
            .arg(&profile)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let _stdin = child.stdin.take();
        let mut detected = false;
        for _ in 0..20 {
            if is_running(&runtime, &profile) {
                detected = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(detected);
        close_game(&runtime, &profile).unwrap();
        assert!(!is_running(&runtime, &profile));
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&base);
    }
}
