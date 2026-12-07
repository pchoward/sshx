//! sshx desktop app: Tauri commands over `sshx-core`.

mod commands;
mod edit;
mod events;
mod files;
mod importing;
mod prompts;
mod queue;
mod state;
mod sync;
mod tab;
mod tunnels;
mod updater;

use std::sync::Arc;

use tauri::Manager;

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("SSHX_LOG")
                .unwrap_or_else(|_| "warn,sshx=info".into()),
        )
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updater::UpdateState::default())
        .setup(|app| {
            let data_dir = match std::env::var_os("SSHX_DATA_DIR") {
                Some(d) => d.into(),
                None => app.path().app_data_dir()?,
            };
            std::fs::create_dir_all(&data_dir)?;
            let broker = Arc::new(prompts::PromptBroker::new(app.handle().clone()));
            let state = Arc::new(state::AppState::new(data_dir, broker));
            state.tunnels.set_app(app.handle().clone());
            state.watches.set_app(app.handle().clone());
            edit::clean_edit_dir(&state.data_dir);
            app.manage(queue::QueueManager::start(
                app.handle().clone(),
                state.clone(),
            ));
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            updater::update_check,
            updater::update_install,
            updater::update_open_page,
            commands::sessions_load,
            commands::sessions_save,
            commands::sessions_protection,
            commands::sessions_unlock,
            commands::sessions_set_protection,
            importing::import_preview,
            importing::import_apply,
            importing::import_discard,
            importing::export_sessions,
            commands::secret_status,
            commands::secret_set,
            commands::connect,
            commands::term_input,
            commands::term_resize,
            commands::term_close,
            commands::log_toggle,
            commands::prompt_answer,
            files::fs_list,
            files::fs_mkdir,
            files::fs_rename,
            files::fs_remove,
            files::fs_dir_size,
            files::fs_change_attrs,
            files::term_cwd,
            files::term_follow,
            files::local_places,
            files::local_list,
            files::local_mkdir,
            files::local_rename,
            files::local_remove,
            files::local_dir_size,
            files::transfer_plan,
            files::transfer_discard,
            queue::queue_add,
            queue::queue_snapshot,
            queue::queue_pause,
            queue::queue_resume,
            queue::queue_cancel,
            queue::queue_clear,
            queue::queue_answer,
            queue::queue_settings,
            files::op_cancel,
            edit::edit_open,
            edit::edit_save,
            edit::edit_stat,
            edit::edit_stage_sudo,
            edit::edit_stage_discard,
            edit::edit_external,
            edit::edit_watch_list,
            edit::edit_watch_stop,
            edit::edit_watch_resolve,
            edit::edit_hold,
            edit::edit_release,
            sync::sync_plan,
            sync::sync_apply,
            sync::sync_discard,
            tunnels::tunnel_list,
            tunnels::tunnel_start,
            tunnels::tunnel_stop,
        ])
        .run(tauri::generate_context!())
        .expect("error while running sshx");
}
