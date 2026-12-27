mod adblock;
mod asset_prefetch;
mod catalog;
mod commands;
mod discord;
mod extension_fetch;
mod external_links;
mod focus;
mod game_extension;
mod games;
mod integration;
mod launcher;
mod linkmeta;
mod process;
mod runtime;
mod shortcuts;
mod updater;
mod util;
mod window_title;
mod xframe;

use tokio::sync::Mutex;

pub struct AppState {
    pub op_lock: Mutex<()>,
}

#[cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
fn parse_launch_arg(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--launch" {
            return args.get(i + 1).cloned();
        }
        if let Some(value) = args[i].strip_prefix("--launch=") {
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
        i += 1;
    }
    None
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg_attr(any(target_os = "ios", target_os = "android"), allow(unused_variables))]
    let args: Vec<String> = std::env::args().collect();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    integration::register_cli();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    updater::cleanup_updates();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if let Some(game_id) = parse_launch_arg(&args) {
        if let Err(err) = launcher::launch_installed_game_cli(&game_id) {
            util::log_launch_error(&game_id, &err);
        }
        return;
    }

    #[cfg(target_os = "linux")]
    launcher::apply_store_gpu_env();

    tauri::Builder::default()
        .setup(|app| {
            // Android has no usable HOME/XDG directories for apps, so take the
            // data directory from Tauri's path resolver once at startup.
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                if let Ok(dir) = app.path().app_data_dir() {
                    util::set_android_data_dir(dir);
                }
            }
            let _ = app;
            Ok(())
        })
        .manage(AppState {
            op_lock: Mutex::new(()),
        })
        .invoke_handler(tauri::generate_handler![
            commands::load_catalog,
            commands::load_cached_catalog,
            commands::refresh_game_metadata,
            commands::get_catalog_sources,
            commands::save_catalog_sources,
            commands::list_installed,
            commands::install_game,
            commands::uninstall_game,
            commands::launch_game,
            commands::open_game_view,
            commands::close_game_view,
            commands::running_games,
            commands::close_game,
            commands::get_runtime_status,
            commands::update_runtimes,
            commands::remove_runtime_version,
            commands::clean_runtime_cache,
            commands::clear_caches,
            commands::get_app_settings,
            commands::set_dedicated_graphics,
            commands::set_play_without_asset_download,
            commands::get_app_version,
            commands::get_platform,
            commands::check_for_update,
            commands::install_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running WebGames Store");
}
