use std::path::Path;
use std::time::Instant;

use tokio::process::Command;
use uuid::Uuid;

use crate::engine::ai_pipeline::select_ai_model_and_scale;
use crate::engine::configure_background_command;
use crate::engine::pipeline::{build_video_filter, shader_filename_for_preset};
use crate::engine::sidecar::resolve_shader_path;
use crate::media::probe::{calculate_target_dimensions, probe_media};
use crate::types::{PreviewResult, TargetResolution, UpscalePreset};

/// Render a 1:1 split-comparison preview (`orig.png` bicubic vs `upscaled.png` AI or `libplacebo`+CAS)
/// at `timestamp_sec` inside `$TEMP/scale-it/previews/<uuid>/`.
#[allow(clippy::too_many_arguments)]
pub async fn generate_preview(
    ffmpeg_path: &str,
    ffprobe_path: &str,
    input_path: &str,
    timestamp_sec: f64,
    target: TargetResolution,
    preset: UpscalePreset,
    resource_dir: Option<&Path>,
    use_libplacebo: bool,
    realesrgan: Option<&str>,
    realesrgan_models: Option<&Path>,
    gpu_id: u32,
) -> Result<PreviewResult, String> {
    if !timestamp_sec.is_finite() || timestamp_sec < 0.0 {
        return Err("Timestamp must be a non-negative finite number".to_string());
    }

    let media = probe_media(ffprobe_path, input_path).await?;
    let (target_w, target_h) =
        calculate_target_dimensions(media.width, media.height, target.height())?;

    let preview_id = Uuid::new_v4().to_string();
    let preview_dir = std::env::temp_dir()
        .join("scale-it")
        .join("previews")
        .join(&preview_id);
    tokio::fs::create_dir_all(&preview_dir)
        .await
        .map_err(|e| format!("Failed to create preview directory: {e}"))?;

    let orig_path = preview_dir.join("orig.png");
    let upscaled_path = preview_dir.join("upscaled.png");
    let orig_out = orig_path.to_string_lossy().to_string();
    let upscaled_out = upscaled_path.to_string_lossy().to_string();

    let ts_str = format!("{timestamp_sec:.3}");
    let orig_vf = format!("scale={target_w}:{target_h}:flags=bicubic");

    let start = Instant::now();

    if preset != UpscalePreset::Fast {
        if let (Some(ai_bin), Some(models_dir)) = (realesrgan, realesrgan_models) {
            let orig_raw_path = preview_dir.join("orig_raw.png");
            let ai_raw_path = preview_dir.join("ai_raw.png");
            let orig_raw_out = orig_raw_path.to_string_lossy().to_string();
            let ai_raw_out = ai_raw_path.to_string_lossy().to_string();

            extract_raw_frame(ffmpeg_path, input_path, &ts_str, &orig_raw_out).await?;

            let (model, scale) = select_ai_model_and_scale(preset, media.height, target_h);
            run_realesrgan_frame(
                ai_bin,
                &orig_raw_out,
                &ai_raw_out,
                models_dir,
                model,
                scale,
                gpu_id,
            )
            .await?;

            let ai_scale_vf =
                format!("scale={target_w}:{target_h}:flags=lanczos,cas=strength=0.25");
            let orig_fut = run_image_vf(ffmpeg_path, &orig_raw_out, &orig_vf, &orig_out);
            let upscaled_fut =
                run_image_vf(ffmpeg_path, &ai_raw_out, &ai_scale_vf, &upscaled_out);

            let join_res = tokio::try_join!(orig_fut, upscaled_fut);
            let _ = tokio::fs::remove_file(&orig_raw_path).await;
            let _ = tokio::fs::remove_file(&ai_raw_path).await;
            join_res?;

            let render_ms = start.elapsed().as_millis() as u64;
            return Ok(PreviewResult {
                original_path: orig_out,
                upscaled_path: upscaled_out,
                render_ms,
            });
        }
    }

    let shader_path = match shader_filename_for_preset(preset) {
        Some(fname) => Some(resolve_shader_path(fname, resource_dir)?),
        None => None,
    };

    let cache_dir = std::env::temp_dir().join("scale-it").join("shader-cache");
    let _ = tokio::fs::create_dir_all(&cache_dir).await;

    let upscaled_vf = build_video_filter(
        target_w,
        target_h,
        shader_path.as_deref(),
        Some(&cache_dir),
        "rgb24",
        use_libplacebo,
    );

    let orig_fut = run_single_frame_png(ffmpeg_path, input_path, &ts_str, &orig_vf, &orig_out);
    let upscaled_fut =
        run_single_frame_png(ffmpeg_path, input_path, &ts_str, &upscaled_vf, &upscaled_out);

    tokio::try_join!(orig_fut, upscaled_fut)?;

    let render_ms = start.elapsed().as_millis() as u64;

    Ok(PreviewResult {
        original_path: orig_out,
        upscaled_path: upscaled_out,
        render_ms,
    })
}

async fn extract_raw_frame(
    ffmpeg_path: &str,
    input_path: &str,
    timestamp_sec: &str,
    output_png: &str,
) -> Result<(), String> {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-ss",
        timestamp_sec,
        "-i",
        input_path,
        "-frames:v",
        "1",
        output_png,
    ]);
    let output = configure_background_command(&mut cmd)
        .output()
        .await
        .map_err(|e| format!("Failed to spawn ffmpeg for raw frame extraction: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Raw preview extraction failed: {}", stderr.trim()));
    }

    Ok(())
}

async fn run_realesrgan_frame(
    realesrgan_bin: &str,
    input_png: &str,
    output_png: &str,
    models_dir: &Path,
    model: &str,
    scale: u32,
    gpu_id: u32,
) -> Result<(), String> {
    let models_str = models_dir.to_string_lossy().to_string();
    let scale_str = scale.to_string();
    let gpu_str = gpu_id.to_string();

    let mut cmd = Command::new(realesrgan_bin);
    cmd.args([
        "-i",
        input_png,
        "-o",
        output_png,
        "-m",
        &models_str,
        "-n",
        model,
        "-s",
        &scale_str,
        "-g",
        &gpu_str,
        "-t",
        "0",
        "-f",
        "png",
    ]);
    let output = configure_background_command(&mut cmd)
        .output()
        .await
        .map_err(|e| format!("Failed to spawn realesrgan-ncnn-vulkan for preview: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("AI preview render failed: {}", stderr.trim()));
    }

    Ok(())
}

async fn run_image_vf(
    ffmpeg_path: &str,
    input_png: &str,
    vf: &str,
    output_png: &str,
) -> Result<(), String> {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-i",
        input_png,
        "-vf",
        vf,
        output_png,
    ]);
    let output = configure_background_command(&mut cmd)
        .output()
        .await
        .map_err(|e| format!("Failed to spawn ffmpeg for preview scaling: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Preview scale failed: {}", stderr.trim()));
    }

    Ok(())
}

async fn run_single_frame_png(
    ffmpeg_path: &str,
    input_path: &str,
    timestamp_sec: &str,
    vf: &str,
    output_png: &str,
) -> Result<(), String> {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-ss",
        timestamp_sec,
        "-i",
        input_path,
        "-frames:v",
        "1",
        "-vf",
        vf,
        output_png,
    ]);
    let output = configure_background_command(&mut cmd)
        .output()
        .await
        .map_err(|e| format!("Failed to spawn ffmpeg for preview: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Preview render failed: {}", stderr.trim()));
    }

    Ok(())
}
