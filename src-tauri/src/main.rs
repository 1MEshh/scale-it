#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod engine;
mod media;
mod queue;
mod types;

use tauri::Manager;

use crate::engine::stream::StreamManager;
use crate::queue::manager::QueueManager;

#[cfg(target_os = "linux")]
fn apply_linux_wayland_nvidia_workaround() {
    use std::path::Path;

    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let has_nvidia = Path::new("/dev/nvidia0").exists() || Path::new("/proc/driver/nvidia").exists();
    if is_wayland
        && has_nvidia
        && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
    {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    apply_linux_wayland_nvidia_workaround();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let manager = QueueManager::new(app.handle().clone());
            app.manage(manager);
            let stream_manager = StreamManager::new();
            app.manage(stream_manager);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::detect_capabilities,
            commands::probe_media,
            commands::generate_preview,
            commands::enqueue_job,
            commands::cancel_job,
            commands::reveal_in_folder,
            commands::start_watch_stream,
            commands::seek_watch_stream,
            commands::report_watch_progress,
            commands::stop_watch_stream,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Scale It");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(stream_mgr) = app_handle.try_state::<StreamManager>() {
                tauri::async_runtime::block_on(stream_mgr.shutdown());
            }
        }
    });
}
