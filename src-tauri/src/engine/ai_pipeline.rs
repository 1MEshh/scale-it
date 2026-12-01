use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use tauri::AppHandle;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::oneshot;

use crate::engine::configure_background_command;
use crate::engine::pipeline::{
    append_encoder_flags, finalize_verified_output, sanitize_job_id, select_output_pix_fmt,
    validate_encoder,
};
use crate::engine::sidecar::SidecarPaths;
use crate::queue::manager::emit_progress;
use crate::types::{MediaInfo, OutputContainer, UpscalePreset, UpscaleRequest};

pub const CHUNK_DURATION_SEC: f64 = 5.0;

#[derive(Debug, Clone, PartialEq)]
pub struct VideoChunk {
    pub index: usize,
    pub start_sec: f64,
    pub duration_sec: Option<f64>,
}

enum CommandError {
    Cancelled,
    Failed(String),
}

/// Select the `realesrgan-ncnn-vulkan` model name and scale factor for a preset and resolution ratio.
pub fn select_ai_model_and_scale(
    preset: UpscalePreset,
    src_h: u32,
    target_h: u32,
) -> (&'static str, u32) {
    match preset {
        UpscalePreset::Cinema | UpscalePreset::Anime | UpscalePreset::DeepAi => {
            let scale = if target_h <= src_h.saturating_mul(2) {
                2
            } else if target_h <= src_h.saturating_mul(3) {
                3
            } else {
                4
            };
            ("realesr-animevideov3", scale)
        }
        UpscalePreset::Gaming => ("realesrgan-x4plus", 4),
        UpscalePreset::Fast => ("realesr-animevideov3", 2),
    }
}

/// Partition a video duration into fixed-length chunks (`chunk_sec` seconds each).
pub fn plan_chunks(duration_sec: f64, chunk_sec: f64) -> Vec<VideoChunk> {
    if !duration_sec.is_finite()
        || duration_sec <= 0.0
        || !chunk_sec.is_finite()
        || chunk_sec <= 0.0
    {
        return vec![VideoChunk {
            index: 0,
            start_sec: 0.0,
            duration_sec: None,
        }];
    }

    let mut chunks = Vec::new();
    let mut index = 0usize;
    loop {
        let start = index as f64 * chunk_sec;
        if start >= duration_sec {
            break;
        }
        let remaining = duration_sec - start;
        if index > 0 && remaining < 0.02 {
            break;
        }
        let dur = remaining.min(chunk_sec);
        chunks.push(VideoChunk {
            index,
            start_sec: start,
            duration_sec: Some(dur),
        });
        index += 1;
    }

    if chunks.is_empty() {
        chunks.push(VideoChunk {
            index: 0,
            start_sec: 0.0,
            duration_sec: Some(duration_sec),
        });
    }

    chunks
}

/// Build arguments to extract PNG frames for a single chunk using fast `-ss` input seeking.
pub fn build_extract_chunk_args(
    input_path: &str,
    in_dir: &Path,
    chunk: &VideoChunk,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
        "-ss".to_string(),
        format!("{:.3}", chunk.start_sec),
    ];

    if let Some(dur) = chunk.duration_sec {
        args.push("-t".to_string());
        args.push(format!("{dur:.3}"));
    }

    let pattern = in_dir.join("%06d.png").to_string_lossy().to_string();
    args.extend([
        "-i".to_string(),
        input_path.to_string(),
        "-fps_mode".to_string(),
        "passthrough".to_string(),
        "-compression_level".to_string(),
        "1".to_string(),
        pattern,
    ]);
    args
}

/// Build arguments for `realesrgan-ncnn-vulkan` directory batch inference.
pub fn build_realesrgan_dir_args(
    in_dir: &Path,
    out_dir: &Path,
    models_dir: &Path,
    model: &str,
    scale: u32,
    gpu_id: u32,
) -> Vec<String> {
    vec![
        "-i".to_string(),
        in_dir.to_string_lossy().to_string(),
        "-o".to_string(),
        out_dir.to_string_lossy().to_string(),
        "-m".to_string(),
        models_dir.to_string_lossy().to_string(),
        "-n".to_string(),
        model.to_string(),
        "-s".to_string(),
        scale.to_string(),
        "-g".to_string(),
        gpu_id.to_string(),
        "-t".to_string(),
        "0".to_string(),
        "-j".to_string(),
        "1:2:2".to_string(),
        "-f".to_string(),
        "png".to_string(),
    ]
}

/// Build FFmpeg arguments to encode AI-upscaled PNG frames into `chunk_<idx>.mkv`.
pub fn build_chunk_encode_args(
    out_dir: &Path,
    chunk_output: &Path,
    fps: f64,
    target_w: u32,
    target_h: u32,
    req: &UpscaleRequest,
    media: &MediaInfo,
) -> Result<Vec<String>, String> {
    validate_encoder(&req.encoder)?;

    let safe_fps = if fps.is_finite() && fps > 0.0 {
        fps
    } else {
        30.0
    };
    let pix_fmt = select_output_pix_fmt(&req.encoder, media);
    let mut vf =
        format!("scale={target_w}:{target_h}:flags=lanczos,cas=strength=0.25,format={pix_fmt}");
    if req.encoder.ends_with("_vaapi") {
        vf.push_str(",hwupload");
    }
    let pattern = out_dir.join("%06d.png").to_string_lossy().to_string();

    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
    ];
    if req.encoder.ends_with("_vaapi") {
        args.push("-vaapi_device".to_string());
        args.push("/dev/dri/renderD128".to_string());
    }
    args.extend([
        "-framerate".to_string(),
        format!("{safe_fps:.3}"),
        "-i".to_string(),
        pattern,
        "-vf".to_string(),
        vf,
    ]);

    append_encoder_flags(&mut args, &req.encoder, req.quality);
    append_color_flags(&mut args, media);

    args.push(chunk_output.to_string_lossy().to_string());
    Ok(args)
}

fn append_color_flags(args: &mut Vec<String>, media: &MediaInfo) {
    if is_known_color_tag(&media.color_primaries) {
        args.push("-color_primaries".to_string());
        args.push(media.color_primaries.clone());
    }
    if is_known_color_tag(&media.color_transfer) {
        args.push("-color_trc".to_string());
        args.push(media.color_transfer.clone());
    }
    if is_known_color_tag(&media.color_space) {
        args.push("-colorspace".to_string());
        args.push(media.color_space.clone());
    }
}

fn is_known_color_tag(val: &str) -> bool {
    let trimmed = val.trim();
    !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unknown")
}

/// Format a chunk path safely for FFmpeg's `concat` demuxer file list.
pub fn format_concat_entry(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let escaped = normalized.replace('\'', "'\\''");
    format!("file '{escaped}'")
}

/// Build FFmpeg arguments to concatenate encoded chunks and copy audio/subtitles/chapters.
pub fn build_concat_args(
    concat_file: &Path,
    input_path: &str,
    container: OutputContainer,
    temp_output_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
        "-f".to_string(),
        "concat".to_string(),
        "-safe".to_string(),
        "0".to_string(),
        "-i".to_string(),
        concat_file.to_string_lossy().to_string(),
        "-i".to_string(),
        input_path.to_string(),
        "-map".to_string(),
        "0:v:0".to_string(),
        "-map".to_string(),
        "1:a?".to_string(),
        "-map".to_string(),
        "1:s?".to_string(),
        "-map_chapters".to_string(),
        "1".to_string(),
        "-c".to_string(),
        "copy".to_string(),
    ];

    if container == OutputContainer::Mp4 {
        args.extend(["-movflags".to_string(), "+faststart".to_string()]);
    }

    args.push(temp_output_path.to_string_lossy().to_string());
    args
}

/// Execute a full chunked AI super-resolution job using `realesrgan-ncnn-vulkan` and `ffmpeg`.
/// Emits `job-progress` updates, supports instant cancellation, and always cleans up temp files.
#[allow(clippy::too_many_arguments)]
pub async fn run_ai_upscale(
    app: &AppHandle,
    req: &UpscaleRequest,
    media: &MediaInfo,
    sidecars: &SidecarPaths,
    target_w: u32,
    target_h: u32,
    temp_output_path: &Path,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> Result<(), String> {
    validate_encoder(&req.encoder)?;
    if req.input_path.trim().is_empty() || req.output_path.trim().is_empty() {
        return Err("Input and output paths must not be empty".to_string());
    }

    let realesrgan_bin = sidecars
        .realesrgan
        .as_deref()
        .ok_or_else(|| "realesrgan-ncnn-vulkan binary is not available".to_string())?;
    let models_dir = sidecars
        .realesrgan_models
        .as_deref()
        .ok_or_else(|| "realesrgan models directory is not available".to_string())?;

    let (model, scale) = select_ai_model_and_scale(req.preset, media.height, target_h);
    let safe_id = sanitize_job_id(&req.id);
    let job_dir = std::env::temp_dir()
        .join("scale-it")
        .join("jobs")
        .join(&safe_id);

    let _ = tokio::fs::remove_dir_all(&job_dir).await;
    tokio::fs::create_dir_all(&job_dir)
        .await
        .map_err(|e| format!("Failed to create AI job directory: {e}"))?;

    let result = run_ai_upscale_inner(
        app,
        req,
        media,
        &sidecars.ffmpeg,
        realesrgan_bin,
        models_dir,
        model,
        scale,
        target_w,
        target_h,
        &job_dir,
        temp_output_path,
        cancel_rx,
    )
    .await;

    let _ = tokio::fs::remove_dir_all(&job_dir).await;

    match result {
        Ok(outcome) => {
            if let Some((final_fps, final_output_path)) = outcome {
                emit_progress(
                    app,
                    &req.id,
                    100.0,
                    final_fps,
                    Some(0.0),
                    "done",
                    Some(final_output_path),
                    None,
                );
            } else {
                let _ = tokio::fs::remove_file(temp_output_path).await;
                emit_progress(app, &req.id, 0.0, 0.0, None, "cancelled", None, None);
            }
            Ok(())
        }
        Err(err) => {
            let _ = tokio::fs::remove_file(temp_output_path).await;
            Err(err)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_ai_upscale_inner(
    app: &AppHandle,
    req: &UpscaleRequest,
    media: &MediaInfo,
    ffmpeg_path: &str,
    realesrgan_bin: &str,
    models_dir: &Path,
    model: &str,
    scale: u32,
    target_w: u32,
    target_h: u32,
    job_dir: &Path,
    temp_output_path: &Path,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> Result<Option<(f64, String)>, String> {
    let chunks = plan_chunks(media.duration_sec, CHUNK_DURATION_SEC);
    let total_duration = if media.duration_sec.is_finite() && media.duration_sec > 0.0 {
        media.duration_sec
    } else {
        0.0
    };
    let in_dir = job_dir.join("in");
    let out_dir = job_dir.join("out");

    let mut chunk_paths: Vec<PathBuf> = Vec::with_capacity(chunks.len());
    let mut completed_video_sec = 0.0_f64;
    let mut completed_frames = 0_u64;
    let job_start = Instant::now();

    for chunk in &chunks {
        if cancel_rx.try_recv().is_ok() {
            return Ok(None);
        }

        let _ = tokio::fs::remove_dir_all(&in_dir).await;
        let _ = tokio::fs::remove_dir_all(&out_dir).await;
        tokio::fs::create_dir_all(&in_dir)
            .await
            .map_err(|e| format!("Failed to prepare chunk input dir: {e}"))?;
        tokio::fs::create_dir_all(&out_dir)
            .await
            .map_err(|e| format!("Failed to prepare chunk output dir: {e}"))?;

        let extract_args = build_extract_chunk_args(&req.input_path, &in_dir, chunk);
        match run_cancellable_command(ffmpeg_path, &extract_args, "ffmpeg extract", cancel_rx).await
        {
            Ok(()) => {}
            Err(CommandError::Cancelled) => return Ok(None),
            Err(CommandError::Failed(e)) => return Err(e),
        }

        let frame_count = count_png_frames(&in_dir).await?;
        if frame_count == 0 {
            let _ = tokio::fs::remove_dir_all(&in_dir).await;
            let _ = tokio::fs::remove_dir_all(&out_dir).await;
            if chunk.index > 0 && !chunk_paths.is_empty() {
                continue;
            }
            return Err("No video frames could be extracted for AI upscaling".to_string());
        }

        let ai_args = build_realesrgan_dir_args(
            &in_dir,
            &out_dir,
            models_dir,
            model,
            scale,
            req.gpu_id,
        );
        let chunk_dur = chunk.duration_sec.unwrap_or(total_duration);
        match run_ai_dir_with_live_progress(
            app,
            &req.id,
            realesrgan_bin,
            &ai_args,
            &out_dir,
            frame_count,
            completed_frames,
            completed_video_sec,
            chunk_dur,
            total_duration,
            chunk.index,
            chunks.len(),
            job_start,
            cancel_rx,
        )
        .await
        {
            Ok(()) => {}
            Err(CommandError::Cancelled) => return Ok(None),
            Err(CommandError::Failed(e)) => return Err(e),
        }

        let chunk_output = job_dir.join(format!("chunk_{:05}.mkv", chunk.index));
        let encode_args = build_chunk_encode_args(
            &out_dir,
            &chunk_output,
            media.fps,
            target_w,
            target_h,
            req,
            media,
        )?;
        match run_cancellable_command(ffmpeg_path, &encode_args, "ffmpeg chunk encode", cancel_rx)
            .await
        {
            Ok(()) => {}
            Err(CommandError::Cancelled) => return Ok(None),
            Err(CommandError::Failed(e)) => return Err(e),
        }

        // Immediately reclaim disk space from raw and upscaled PNGs
        let _ = tokio::fs::remove_dir_all(&in_dir).await;
        let _ = tokio::fs::remove_dir_all(&out_dir).await;

        chunk_paths.push(chunk_output);
        completed_frames += frame_count;
        completed_video_sec += chunk_dur;

        let elapsed = job_start.elapsed().as_secs_f64().max(0.001);
        let overall_fps = completed_frames as f64 / elapsed;
        let percent = if total_duration > 0.0 {
            ((completed_video_sec / total_duration) * 98.0).clamp(0.0, 98.0)
        } else {
            (((chunk.index + 1) as f64 / chunks.len() as f64) * 98.0).clamp(0.0, 98.0)
        };
        let eta_sec = if total_duration > completed_video_sec && completed_video_sec > 0.0 {
            Some(elapsed * (total_duration - completed_video_sec) / completed_video_sec)
        } else {
            None
        };

        emit_progress(
            app,
            &req.id,
            percent,
            overall_fps,
            eta_sec,
            "running",
            None,
            None,
        );
    }

    if chunk_paths.is_empty() {
        return Err("AI pipeline produced no output chunks".to_string());
    }

    let concat_file = job_dir.join("concat.txt");
    let concat_contents: String = chunk_paths
        .iter()
        .map(|p| format_concat_entry(p))
        .collect::<Vec<_>>()
        .join("\n");
    tokio::fs::write(&concat_file, format!("{concat_contents}\n"))
        .await
        .map_err(|e| format!("Failed to write concat manifest: {e}"))?;

    let concat_args =
        build_concat_args(&concat_file, &req.input_path, req.container, temp_output_path);
    match run_cancellable_command(ffmpeg_path, &concat_args, "ffmpeg concat", cancel_rx).await {
        Ok(()) => {}
        Err(CommandError::Cancelled) => return Ok(None),
        Err(CommandError::Failed(e)) => return Err(e),
    }

    let final_output_path = finalize_verified_output(temp_output_path, &req.output_path).await?;

    let elapsed = job_start.elapsed().as_secs_f64().max(0.001);
    let final_fps = completed_frames as f64 / elapsed;
    Ok(Some((final_fps, final_output_path)))
}

async fn count_png_frames(dir: &Path) -> Result<u64, String> {
    let mut entries = tokio::fs::read_dir(dir)
        .await
        .map_err(|e| format!("Failed to read extracted frames directory: {e}"))?;
    let mut count = 0_u64;
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|e| format!("Failed to scan extracted frames: {e}"))?
    {
        let p = entry.path();
        if p.extension()
            .and_then(|e| e.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("png"))
            .unwrap_or(false)
        {
            count += 1;
        }
    }
    Ok(count)
}

#[allow(clippy::too_many_arguments)]
async fn run_ai_dir_with_live_progress(
    app: &AppHandle,
    job_id: &str,
    program: &str,
    args: &[String],
    out_dir: &Path,
    chunk_frame_count: u64,
    completed_frames_before: u64,
    completed_video_sec_before: f64,
    chunk_dur: f64,
    total_duration: f64,
    chunk_index: usize,
    total_chunks: usize,
    job_start: Instant,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> Result<(), CommandError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_background_command(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| CommandError::Failed(format!("Failed to start realesrgan-ncnn-vulkan: {e}")))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut out) = stdout {
            let _ = out.read_to_end(&mut buf).await;
        }
    });

    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf).await;
        }
        buf
    });

    let mut ticker = tokio::time::interval(Duration::from_millis(300));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = stdout_task.await;
                let _ = stderr_task.await;
                return Err(CommandError::Cancelled);
            }
            status = child.wait() => {
                let _ = stdout_task.await;
                let err_text = stderr_task.await.unwrap_or_default();
                return match status {
                    Ok(exit) if exit.success() => Ok(()),
                    Ok(exit) => {
                        let tail = err_text
                            .lines()
                            .rev()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("")
                            .trim();
                        let msg = if tail.is_empty() {
                            format!("realesrgan-ncnn-vulkan exited with status {exit}")
                        } else {
                            format!("realesrgan-ncnn-vulkan failed: {tail}")
                        };
                        Err(CommandError::Failed(msg))
                    }
                    Err(e) => Err(CommandError::Failed(format!(
                        "Failed waiting on realesrgan-ncnn-vulkan: {e}"
                    ))),
                };
            }
            _ = ticker.tick() => {
                if let Ok(done_in_chunk) = count_png_frames(out_dir).await {
                    let frac = if chunk_frame_count > 0 {
                        (done_in_chunk as f64 / chunk_frame_count as f64).clamp(0.0, 0.99)
                    } else {
                        0.0
                    };
                    let total_done_frames = completed_frames_before + done_in_chunk;
                    let elapsed = job_start.elapsed().as_secs_f64().max(0.001);
                    let overall_fps = total_done_frames as f64 / elapsed;
                    let current_sec = completed_video_sec_before + (chunk_dur * frac);
                    let percent = if total_duration > 0.0 {
                        ((current_sec / total_duration) * 98.0).clamp(0.0, 98.0)
                    } else {
                        (((chunk_index as f64 + frac) / total_chunks.max(1) as f64) * 98.0).clamp(0.0, 98.0)
                    };
                    let eta_sec = if total_duration > current_sec && current_sec > 0.05 {
                        Some(elapsed * (total_duration - current_sec) / current_sec)
                    } else {
                        None
                    };
                    emit_progress(app, job_id, percent, overall_fps, eta_sec, "running", None, None);
                }
            }
        }
    }
}

async fn run_cancellable_command(
    program: &str,
    args: &[String],
    label: &str,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> Result<(), CommandError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_background_command(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| CommandError::Failed(format!("Failed to start {label}: {e}")))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut out) = stdout {
            let _ = out.read_to_end(&mut buf).await;
        }
    });

    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf).await;
        }
        buf
    });

    tokio::select! {
        biased;
        _ = &mut *cancel_rx => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            Err(CommandError::Cancelled)
        }
        status = child.wait() => {
            let _ = stdout_task.await;
            let err_text = stderr_task.await.unwrap_or_default();
            match status {
                Ok(exit) if exit.success() => Ok(()),
                Ok(exit) => {
                    let tail = err_text
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("")
                        .trim();
                    let msg = if tail.is_empty() {
                        format!("{label} exited with status {exit}")
                    } else {
                        format!("{label} failed: {tail}")
                    };
                    Err(CommandError::Failed(msg))
                }
                Err(e) => Err(CommandError::Failed(format!(
                    "Failed waiting on {label}: {e}"
                ))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{QualityTier, TargetResolution};

    fn sample_media(bit_depth: u8, hdr10: bool) -> MediaInfo {
        MediaInfo {
            path: "/tmp/input.mkv".to_string(),
            file_name: "input.mkv".to_string(),
            width: 1280,
            height: 720,
            display_aspect_ratio: "16:9".to_string(),
            fps: 23.976,
            duration_sec: 12.0,
            file_size_bytes: 1000,
            codec: "h264".to_string(),
            pix_fmt: "yuv420p".to_string(),
            bit_depth,
            color_space: "bt709".to_string(),
            color_primaries: "bt709".to_string(),
            color_transfer: "bt709".to_string(),
            is_hdr10: hdr10,
            is_dolby_vision: false,
            is_interlaced: false,
            audio_streams: 1,
            subtitle_streams: 0,
            mp4_compatible: true,
        }
    }

    #[test]
    fn test_select_ai_model_and_scale() {
        // 960p -> 4K (2160): 960*2=1920 < 2160 <= 960*3=2880 => scale 3
        assert_eq!(
            select_ai_model_and_scale(UpscalePreset::Cinema, 960, 2160),
            ("realesr-animevideov3", 3)
        );
        // 1080p -> 4K (2160): 1080*2=2160 => scale 2
        assert_eq!(
            select_ai_model_and_scale(UpscalePreset::Cinema, 1080, 2160),
            ("realesr-animevideov3", 2)
        );
        // 720p -> 4K (2160): 720*3=2160 => scale 3
        assert_eq!(
            select_ai_model_and_scale(UpscalePreset::Anime, 720, 2160),
            ("realesr-animevideov3", 3)
        );
        // 480p -> 4K (2160): 480*3=1440 < 2160 => scale 4
        assert_eq!(
            select_ai_model_and_scale(UpscalePreset::Cinema, 480, 2160),
            ("realesr-animevideov3", 4)
        );
        // Gaming always uses realesrgan-x4plus at scale 4
        assert_eq!(
            select_ai_model_and_scale(UpscalePreset::Gaming, 1080, 2160),
            ("realesrgan-x4plus", 4)
        );
        // Fast defaults to animevideov3 x2
        assert_eq!(
            select_ai_model_and_scale(UpscalePreset::Fast, 720, 1440),
            ("realesr-animevideov3", 2)
        );
        // DeepAi selects adaptive animevideov3 scale
        assert_eq!(
            select_ai_model_and_scale(UpscalePreset::DeepAi, 1080, 2160),
            ("realesr-animevideov3", 2)
        );
        assert_eq!(
            select_ai_model_and_scale(UpscalePreset::DeepAi, 720, 2160),
            ("realesr-animevideov3", 3)
        );
    }

    #[test]
    fn test_build_extract_chunk_args_uses_fast_png_compression() {
        let chunk = VideoChunk {
            index: 0,
            start_sec: 5.0,
            duration_sec: Some(5.0),
        };
        let args = build_extract_chunk_args("/tmp/in.mkv", Path::new("/tmp/frames"), &chunk);
        let len = args.len();
        assert!(len >= 3);
        assert_eq!(args[len - 3], "-compression_level");
        assert_eq!(args[len - 2], "1");
        assert!(args[len - 1].ends_with("%06d.png"));
    }

    #[test]
    fn test_plan_chunks_exact_and_remainder() {
        let exact = plan_chunks(10.0, 5.0);
        assert_eq!(
            exact,
            vec![
                VideoChunk {
                    index: 0,
                    start_sec: 0.0,
                    duration_sec: Some(5.0),
                },
                VideoChunk {
                    index: 1,
                    start_sec: 5.0,
                    duration_sec: Some(5.0),
                },
            ]
        );

        let remainder = plan_chunks(12.5, 5.0);
        assert_eq!(remainder.len(), 3);
        assert_eq!(remainder[2].start_sec, 10.0);
        assert_eq!(remainder[2].duration_sec, Some(2.5));

        let unknown_dur = plan_chunks(0.0, 5.0);
        assert_eq!(
            unknown_dur,
            vec![VideoChunk {
                index: 0,
                start_sec: 0.0,
                duration_sec: None,
            }]
        );
    }

    #[test]
    fn test_plan_chunks_skips_tiny_trailing_stub() {
        let chunks = plan_chunks(10.005, 5.0);
        assert_eq!(chunks.len(), 2);

        let single_short = plan_chunks(0.01, 5.0);
        assert_eq!(single_short.len(), 1);
        assert_eq!(single_short[0].duration_sec, Some(0.01));
    }

    #[test]
    fn test_build_chunk_encode_args_preserves_color_and_cas() {
        let req = UpscaleRequest {
            id: "job-ai-1".to_string(),
            input_path: "/tmp/in.mkv".to_string(),
            output_path: "/tmp/out.mkv".to_string(),
            target: TargetResolution::P2160,
            preset: UpscalePreset::Cinema,
            quality: QualityTier::High,
            container: OutputContainer::Mkv,
            encoder: "hevc_nvenc".to_string(),
            gpu_id: 0,
        };
        let media = sample_media(10, true);
        let args = build_chunk_encode_args(
            Path::new("/tmp/job/out"),
            Path::new("/tmp/job/chunk_00000.mkv"),
            media.fps,
            3840,
            2160,
            &req,
            &media,
        )
        .unwrap();

        assert!(args.contains(&"scale=3840:2160:flags=lanczos,cas=strength=0.25,format=p010le".to_string()));
        assert!(args.contains(&"-color_primaries".to_string()));
        assert!(args.contains(&"-color_trc".to_string()));
        assert!(args.contains(&"-colorspace".to_string()));
        assert!(args.contains(&"hevc_nvenc".to_string()));
    }

    #[test]
    fn test_build_chunk_encode_args_omits_unknown_color() {
        let req = UpscaleRequest {
            id: "job-ai-2".to_string(),
            input_path: "/tmp/in.mp4".to_string(),
            output_path: "/tmp/out.mp4".to_string(),
            target: TargetResolution::P1440,
            preset: UpscalePreset::Gaming,
            quality: QualityTier::Balanced,
            container: OutputContainer::Mp4,
            encoder: "libx264".to_string(),
            gpu_id: 0,
        };
        let mut media = sample_media(8, false);
        media.color_primaries = "unknown".to_string();
        media.color_transfer = "unknown".to_string();
        media.color_space = "".to_string();

        let args = build_chunk_encode_args(
            Path::new("/tmp/job/out"),
            Path::new("/tmp/job/chunk_00000.mkv"),
            media.fps,
            2560,
            1440,
            &req,
            &media,
        )
        .unwrap();

        assert!(!args.contains(&"-color_primaries".to_string()));
        assert!(!args.contains(&"-color_trc".to_string()));
        assert!(!args.contains(&"-colorspace".to_string()));
    }

    #[test]
    fn test_format_concat_entry_escapes_quotes() {
        let p = Path::new("/tmp/o'brien/chunk_00000.mkv");
        assert_eq!(
            format_concat_entry(p),
            "file '/tmp/o'\\''brien/chunk_00000.mkv'"
        );
    }
}
