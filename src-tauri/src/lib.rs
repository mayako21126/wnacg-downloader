mod commands;
mod config;
mod db_sync;
mod download_manager;
mod errors;
mod events;
mod export;
mod extensions;
mod library_move;
mod library_tags;
mod logger;
mod organizer;
mod tag_match;
mod types;
mod utils;
mod wnacg_client;

use anyhow::Context;
use config::Config;
use download_manager::DownloadManager;
use events::{
    DownloadSleepingEvent, DownloadSpeedEvent, DownloadTaskEvent, ExportCbzEvent, ExportPdfEvent,
    LogEvent,
};
use parking_lot::RwLock;
use tauri::{Manager, Wry};
use wnacg_client::WnacgClient;

use crate::{
    commands::*,
    db_sync::{apply_db_sync, backup_db, preview_db_sync},
    events::DownloadShelfEvent,
    library_move::{
        apply_metadata_tag_fix, execute_library_move, preview_library_move,
        preview_metadata_tag_fix,
    },
    library_tags::{apply_library_tags, preview_library_tags},
    organizer::{
        execute_merge_library, execute_organize, get_author_map, preview_merge_library,
        preview_organize, resolve_author_ambiguity, scan_author_map,
    },
};

fn generate_context() -> tauri::Context<Wry> {
    tauri::generate_context!()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri_specta::Builder::<Wry>::new()
        .commands(tauri_specta::collect_commands![
            greet,
            get_config,
            save_config,
            login,
            get_user_profile,
            search_by_keyword,
            search_by_tag,
            get_comic,
            get_collection,
            resolve_comic_ids,
            get_author_map,
            scan_author_map,
            resolve_author_ambiguity,
            preview_organize,
            preview_merge_library,
            execute_merge_library,
            execute_organize,
            preview_db_sync,
            apply_db_sync,
            backup_db,
            preview_library_move,
            execute_library_move,
            preview_metadata_tag_fix,
            apply_metadata_tag_fix,
            preview_library_tags,
            apply_library_tags,
            get_shelf,
            download_shelf,
            create_download_task,
            pause_download_task,
            resume_download_task,
            cancel_download_task,
            get_downloaded_comics,
            export_pdf,
            export_cbz,
            get_logs_dir_size,
            show_path_in_file_manager,
            get_cover_data,
        ])
        .events(tauri_specta::collect_events![
            LogEvent,
            DownloadTaskEvent,
            DownloadSpeedEvent,
            ExportPdfEvent,
            ExportCbzEvent,
            DownloadSleepingEvent,
            DownloadShelfEvent,
        ]);

    #[cfg(debug_assertions)]
    builder
        .export(
            specta_typescript::Typescript::default()
                .bigint(specta_typescript::BigIntExportBehavior::Number)
                .formatter(specta_typescript::formatter::prettier)
                .header("// @ts-nocheck"), // 跳过检查
            "../src/bindings.ts",
        )
        .expect("Failed to export typescript bindings");

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);

            let app_data_dir = app
                .path()
                .app_data_dir()
                .context("获取app_data_dir目录失败")?;

            std::fs::create_dir_all(&app_data_dir).context(format!(
                "创建app_data_dir目录`{}`失败",
                app_data_dir.display()
            ))?;

            let config = Config::new(app.handle())?;
            let open_devtools = config.open_devtools;
            app.manage(RwLock::new(config));

            let wnacg_client = WnacgClient::new(app.handle().clone());
            app.manage(wnacg_client);

            let download_manager = DownloadManager::new(app.handle());
            app.manage(download_manager);

            logger::init(app.handle())?;

            // 按配置决定是否打开 WebView 调试面板（需 devtools feature，默认关闭）
            if open_devtools {
                if let Some(window) = app.get_webview_window("main") {
                    window.open_devtools();
                }
            }

            Ok(())
        })
        .run(generate_context())
        .expect("error while running tauri application");
}
