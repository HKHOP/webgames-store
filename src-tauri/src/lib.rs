mod adblock;
mod catalog;
mod commands;
mod discord;
mod extension_fetch;
mod external_links;
mod focus;
mod game_extension;
mod games;
mod integration;
#[cfg(target_os = "ios")]
mod ios_game_view;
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
    let args: Vec<String> = std::env::args().collect();
    #[cfg(not(target_os = "ios"))]
    integration::register_cli();
    #[cfg(not(target_os = "ios"))]
    updater::cleanup_updates();
    #[cfg(not(target_os = "ios"))]
    if let Some(game_id) = parse_launch_arg(&args) {
        if let Err(err) = launcher::launch_installed_game_cli(&game_id) {
            util::log_launch_error(&game_id, &err);
        }
        return;
    }

    #[cfg(target_os = "linux")]
    launcher::apply_store_gpu_env();

    tauri::Builder::default()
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
            commands::get_app_version,
            commands::get_platform,
            commands::check_for_update,
            commands::install_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running WebGames Store");
}
