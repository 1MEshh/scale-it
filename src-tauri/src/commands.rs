use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, State};
use tokio::process::Command;

use crate::engine::hardware::{detect_best_tier, enumerate_gpus, probe_encoders};
use crate::engine::preview;
use crate::engine::sidecar::resolve_sidecars;
use crate::media::probe;
use crate::queue::manager::QueueManager;
use crate::types::{
    MediaInfo, PreviewResult, SystemCapabilities, TargetResolution, UpscalePreset, UpscaleRequest,
};

fn get_resource_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().resource_dir().ok()
}

#[tauri::command]
pub async fn detect_capabilities(app: AppHandle) -> Result<SystemCapabilities, String> {
    let resource_dir = get_resource_dir(&app);
    let sidecars = resolve_sidecars(resource_dir.as_deref()).await?;

    let (gpus, supported_encoders) =
        tokio::join!(enumerate_gpus(), probe_encoders(&sidecars.ffmpeg));

    let selected_gpu_id = gpus.first().map(|g| g.id).unwrap_or(0);
    let selected_tier =
        detect_best_tier(&sidecars.ffmpeg, sidecars.has_libplacebo, &supported_encoders).await;

    Ok(SystemCapabilities {
        ffmpeg_path: sidecars.ffmpeg,
        ffprobe_path: sidecars.ffprobe,
        has_libplacebo: sidecars.has_libplacebo,
        has_realesrgan: sidecars.realesrgan.is_some() && sidecars.realesrgan_models.is_some(),
        realesrgan_path: sidecars.realesrgan,
        gpus,
        selected_gpu_id,
        supported_encoders,
        selected_tier,
    })
}

#[tauri::command]
pub async fn probe_media(app: AppHandle, path: String) -> Result<MediaInfo, String> {
    let resource_dir = get_resource_dir(&app);
    let sidecars = resolve_sidecars(resource_dir.as_deref()).await?;
    probe::probe_media(&sidecars.ffprobe, &path).await
}

#[tauri::command]
pub async fn generate_preview(
    app: AppHandle,
    input_path: String,
    timestamp_sec: f64,
    target: TargetResolution,
    preset: UpscalePreset,
    gpu_id: Option<u32>,
) -> Result<PreviewResult, String> {
    let resource_dir = get_resource_dir(&app);
    let sidecars = resolve_sidecars(resource_dir.as_deref()).await?;
    let resolved_gpu_id = match gpu_id {
        Some(id) => id,
        None => enumerate_gpus().await.first().map(|g| g.id).unwrap_or(0),
    };
    preview::generate_preview(
        &sidecars.ffmpeg,
        &sidecars.ffprobe,
        &input_path,
        timestamp_sec,
        target,
        preset,
        resource_dir.as_deref(),
        sidecars.has_libplacebo,
        sidecars.realesrgan.as_deref(),
        sidecars.realesrgan_models.as_deref(),
        resolved_gpu_id,
    )
    .await
}

#[tauri::command]
pub async fn enqueue_job(
    app: AppHandle,
    state: State<'_, QueueManager>,
    request: UpscaleRequest,
) -> Result<(), String> {
    let resource_dir = get_resource_dir(&app);
    state.enqueue(&app, request, resource_dir).await
}

#[tauri::command]
pub async fn cancel_job(
    app: AppHandle,
    state: State<'_, QueueManager>,
    id: String,
) -> Result<(), String> {
    state.cancel(&app, &id).await
}

#[tauri::command]
pub async fn reveal_in_folder(path: String) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("Path cannot be empty".to_string());
    }

    let target = Path::new(&path);
    if !target.exists() {
        return Err(format!("Path does not exist: {path}"));
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .arg(format!("/select,{path}"))
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .args(["-R", &path])
            .spawn()
            .map_err(|e| format!("Failed to open Finder: {e}"))?;
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let dir = if target.is_dir() {
            target
        } else {
            target.parent().unwrap_or_else(|| Path::new("."))
        };
        Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("Failed to open file manager: {e}"))?;
        return Ok(());
    }

    #[allow(unreachable_code)]
    Err("Unsupported operating system".to_string())
}
