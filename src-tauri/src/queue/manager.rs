use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, Mutex};

use crate::engine::ai_pipeline::run_ai_upscale;
use crate::engine::configure_background_command;
use crate::engine::pipeline::{
    build_ffmpeg_args, build_temp_output_path, finalize_verified_output,
    shader_filename_for_preset, PipelineConfig,
};
use crate::engine::sidecar::{resolve_shader_path, resolve_sidecars};
use crate::media::probe::{calculate_target_dimensions, probe_media};
use crate::types::{JobProgressEvent, UpscalePreset, UpscaleRequest};

#[derive(Debug, Clone, PartialEq)]
pub struct ProgressSnapshot {
    pub percent: f64,
    pub fps: f64,
    pub eta_sec: Option<f64>,
}

/// Stateful line-by-line parser for FFmpeg `-progress pipe:1` output.
#[derive(Debug, Default)]
pub struct ProgressParser {
    fps: f64,
    out_time_sec: f64,
    speed: Option<f64>,
}

impl ProgressParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a single line from FFmpeg `-progress pipe:1`.
    /// Returns `Some(ProgressSnapshot)` when a `progress=continue` or `progress=end` block completes.
    pub fn feed_line(&mut self, line: &str, total_duration_sec: f64) -> Option<ProgressSnapshot> {
        let trimmed = line.trim();
        let (key, val) = trimmed.split_once('=')?;

        match key.trim() {
            "fps" => {
                if let Ok(v) = val.trim().parse::<f64>() {
                    if v.is_finite() && v >= 0.0 {
                        self.fps = v;
                    }
                }
            }
            "out_time_us" => {
                if let Ok(us) = val.trim().parse::<f64>() {
                    if us.is_finite() && us >= 0.0 {
                        self.out_time_sec = us / 1_000_000.0;
                    }
                }
            }
            "out_time" => {
                if let Some(sec) = parse_hms_timestamp(val.trim()) {
                    self.out_time_sec = sec;
                }
            }
            "speed" => {
                let s = val.trim().trim_end_matches('x');
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() && v > 0.0 {
                        self.speed = Some(v);
                    }
                }
            }
            "progress" => {
                let state = val.trim();
                let percent = if state == "end" {
                    100.0
                } else if total_duration_sec > 0.0 {
                    ((self.out_time_sec / total_duration_sec) * 100.0).clamp(0.0, 99.9)
                } else {
                    0.0
                };

                let eta_sec = if state == "end" {
                    Some(0.0)
                } else if total_duration_sec > self.out_time_sec {
                    self.speed
                        .filter(|&sp| sp > 0.0)
                        .map(|sp| (total_duration_sec - self.out_time_sec) / sp)
                } else {
                    None
                };

                return Some(ProgressSnapshot {
                    percent,
                    fps: self.fps,
                    eta_sec,
                });
            }
            _ => {}
        }

        None
    }
}

fn parse_hms_timestamp(ts: &str) -> Option<f64> {
    let mut parts = ts.split(':');
    let h = parts.next()?.parse::<f64>().ok()?;
    let m = parts.next()?.parse::<f64>().ok()?;
    let s = parts.next()?.parse::<f64>().ok()?;
    if h.is_finite() && m.is_finite() && s.is_finite() && h >= 0.0 && m >= 0.0 && s >= 0.0 {
        Some(h * 3600.0 + m * 60.0 + s)
    } else {
        None
    }
}

struct QueuedJob {
    request: UpscaleRequest,
    resource_dir: Option<PathBuf>,
}

#[derive(Clone)]
pub struct QueueManager {
    tx: mpsc::UnboundedSender<QueuedJob>,
    active_cancels: Arc<Mutex<HashMap<String, oneshot::Sender<()>>>>,
    cancelled_pending: Arc<Mutex<HashSet<String>>>,
}

impl QueueManager {
    pub fn new(app: AppHandle) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<QueuedJob>();
        let active_cancels: Arc<Mutex<HashMap<String, oneshot::Sender<()>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let cancelled_pending: Arc<Mutex<HashSet<String>>> =
            Arc::new(Mutex::new(HashSet::new()));

        let cancels_clone = Arc::clone(&active_cancels);
        let pending_clone = Arc::clone(&cancelled_pending);

        tauri::async_runtime::spawn(async move {
            while let Some(job) = rx.recv().await {
                let job_id = job.request.id.clone();

                // Check if cancelled while waiting in queue
                let was_cancelled = {
                    let mut set = pending_clone.lock().await;
                    set.remove(&job_id)
                };

                if was_cancelled {
                    emit_progress(&app, &job_id, 0.0, 0.0, None, "cancelled", None, None);
                    continue;
                }

                let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
                {
                    let mut map = cancels_clone.lock().await;
                    map.insert(job_id.clone(), cancel_tx);
                }

                run_job(
                    &app,
                    job.request,
                    job.resource_dir.as_deref(),
                    cancel_rx,
                )
                .await;

                {
                    let mut map = cancels_clone.lock().await;
                    map.remove(&job_id);
                }
            }
        });

        Self {
            tx,
            active_cancels,
            cancelled_pending,
        }
    }

    pub async fn enqueue(
        &self,
        app: &AppHandle,
        request: UpscaleRequest,
        resource_dir: Option<PathBuf>,
    ) -> Result<(), String> {
        if request.id.trim().is_empty() {
            return Err("Job ID cannot be empty".to_string());
        }

        emit_progress(app, &request.id, 0.0, 0.0, None, "queued", None, None);

        self.tx
            .send(QueuedJob {
                request,
                resource_dir,
            })
            .map_err(|_| "Upscale queue worker is no longer running".to_string())
    }

    pub async fn cancel(&self, app: &AppHandle, job_id: &str) -> Result<(), String> {
        let maybe_tx = {
            let mut map = self.active_cancels.lock().await;
            map.remove(job_id)
        };

        if let Some(tx) = maybe_tx {
            let _ = tx.send(());
            return Ok(());
        }

        {
            let mut pending = self.cancelled_pending.lock().await;
            pending.insert(job_id.to_string());
        }
        emit_progress(app, job_id, 0.0, 0.0, None, "cancelled", None, None);
        Ok(())
    }
}

async fn run_job(
    app: &AppHandle,
    req: UpscaleRequest,
    resource_dir: Option<&Path>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let job_id = req.id.clone();
    emit_progress(app, &job_id, 0.0, 0.0, None, "running", None, None);

    let sidecars = match resolve_sidecars(resource_dir).await {
        Ok(s) => s,
        Err(e) => {
            emit_progress(app, &job_id, 0.0, 0.0, None, "error", None, Some(e));
            return;
        }
    };

    let media = match probe_media(&sidecars.ffprobe, &req.input_path).await {
        Ok(m) => m,
        Err(e) => {
            emit_progress(app, &job_id, 0.0, 0.0, None, "error", None, Some(e));
            return;
        }
    };

    let (target_w, target_h) =
        match calculate_target_dimensions(media.width, media.height, req.target.height()) {
            Ok(dims) => dims,
            Err(e) => {
                emit_progress(app, &job_id, 0.0, 0.0, None, "error", None, Some(e));
                return;
            }
        };

    if let Err(e) = ensure_output_parent_and_space(&req.output_path, media.file_size_bytes).await {
        emit_progress(app, &job_id, 0.0, 0.0, None, "error", None, Some(e));
        return;
    }

    let temp_output_path = match build_temp_output_path(&req.output_path, req.container, &req.id) {
        Ok(p) => p,
        Err(e) => {
            emit_progress(app, &job_id, 0.0, 0.0, None, "error", None, Some(e));
            return;
        }
    };

    let use_ai = req.preset != UpscalePreset::Fast
        && sidecars.realesrgan.is_some()
        && sidecars.realesrgan_models.is_some();

    if use_ai {
        if let Err(e) = run_ai_upscale(
            app,
            &req,
            &media,
            &sidecars,
            target_w,
            target_h,
            &temp_output_path,
            &mut cancel_rx,
        )
        .await
        {
            emit_progress(app, &job_id, 0.0, 0.0, None, "error", None, Some(e));
        }
        return;
    }

    let shader_path = match shader_filename_for_preset(req.preset) {
        Some(fname) => match resolve_shader_path(fname, resource_dir) {
            Ok(p) => Some(p),
            Err(e) => {
                emit_progress(app, &job_id, 0.0, 0.0, None, "error", None, Some(e));
                return;
            }
        },
        None => None,
    };

    let cache_dir = std::env::temp_dir().join("scale-it").join("shader-cache");
    let _ = tokio::fs::create_dir_all(&cache_dir).await;

    let cfg = PipelineConfig {
        target_width: target_w,
        target_height: target_h,
        shader_path,
        shader_cache_dir: Some(cache_dir),
        temp_output_path: temp_output_path.clone(),
        use_libplacebo: sidecars.has_libplacebo,
    };

    let args = match build_ffmpeg_args(&req, &media, &cfg) {
        Ok(a) => a,
        Err(e) => {
            emit_progress(app, &job_id, 0.0, 0.0, None, "error", None, Some(e));
            return;
        }
    };

    let mut cmd = Command::new(&sidecars.ffmpeg);
    cmd.args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_background_command(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            emit_progress(
                app,
                &job_id,
                0.0,
                0.0,
                None,
                "error",
                None,
                Some(format!("Failed to start ffmpeg: {e}")),
            );
            return;
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf).await;
        }
        buf
    });

    let app_clone = app.clone();
    let job_id_clone = job_id.clone();
    let duration = media.duration_sec;

    let progress_task = tokio::spawn(async move {
        if let Some(out) = stdout {
            let mut lines = BufReader::new(out).lines();
            let mut parser = ProgressParser::new();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(snap) = parser.feed_line(&line, duration) {
                    emit_progress(
                        &app_clone,
                        &job_id_clone,
                        snap.percent,
                        snap.fps,
                        snap.eta_sec,
                        "running",
                        None,
                        None,
                    );
                }
            }
        }
    });

    tokio::select! {
        _ = &mut cancel_rx => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = progress_task.await;
            let _ = stderr_task.await;
            let _ = tokio::fs::remove_file(&temp_output_path).await;
            emit_progress(app, &job_id, 0.0, 0.0, None, "cancelled", None, None);
        }
        status = child.wait() => {
            let _ = progress_task.await;
            let err_text = stderr_task.await.unwrap_or_default();
            match status {
                Ok(exit) if exit.success() => {
                    match finalize_verified_output(&temp_output_path, &req.output_path).await {
                        Ok(final_output_path) => {
                            emit_progress(
                                app,
                                &job_id,
                                100.0,
                                0.0,
                                Some(0.0),
                                "done",
                                Some(final_output_path),
                                None,
                            );
                        }
                        Err(e) => {
                            emit_progress(
                                app,
                                &job_id,
                                0.0,
                                0.0,
                                None,
                                "error",
                                None,
                                Some(e),
                            );
                        }
                    }
                }
                Ok(exit) => {
                    let _ = tokio::fs::remove_file(&temp_output_path).await;
                    let msg = if err_text.trim().is_empty() {
                        format!("ffmpeg exited with status {exit}")
                    } else {
                        err_text.lines().last().unwrap_or("ffmpeg failed").to_string()
                    };
                    emit_progress(app, &job_id, 0.0, 0.0, None, "error", None, Some(msg));
                }
                Err(e) => {
                    let _ = tokio::fs::remove_file(&temp_output_path).await;
                    emit_progress(
                        app,
                        &job_id,
                        0.0,
                        0.0,
                        None,
                        "error",
                        None,
                        Some(format!("Failed waiting on ffmpeg: {e}")),
                    );
                }
            }
        }
    };
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_progress(
    app: &AppHandle,
    id: &str,
    percent: f64,
    fps: f64,
    eta_sec: Option<f64>,
    status: &str,
    output_path: Option<String>,
    error: Option<String>,
) {
    let payload = JobProgressEvent {
        id: id.to_string(),
        percent,
        fps,
        eta_sec,
        status: status.to_string(),
        output_path,
        error,
    };
    let _ = app.emit("job-progress", payload);
}

async fn ensure_output_parent_and_space(
    output_path: &str,
    input_size_bytes: u64,
) -> Result<(), String> {
    let out = Path::new(output_path);
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| format!("Cannot create output directory: {e}"))?;

    // Require at least 100 MB or half the input file size
    let required_bytes = (input_size_bytes / 2).max(100 * 1024 * 1024);

    #[cfg(unix)]
    {
        if let Some(avail) = check_unix_free_space_bytes(parent).await {
            if avail < required_bytes {
                return Err(format!(
                    "Insufficient disk space in output directory ({} MB available, at least {} MB required)",
                    avail / (1024 * 1024),
                    required_bytes / (1024 * 1024)
                ));
            }
        }
    }

    #[cfg(not(unix))]
    {
        let _ = required_bytes;
    }

    Ok(())
}

#[cfg(unix)]
async fn check_unix_free_space_bytes(dir: &Path) -> Option<u64> {
    let output = Command::new("df")
        .arg("-Pk")
        .arg(dir)
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let data_line = stdout.lines().nth(1)?;
    let cols: Vec<&str> = data_line.split_whitespace().collect();
    // POSIX df -Pk columns: Filesystem 1024-blocks Used Available Capacity Mounted-on
    let avail_kb = cols.get(3)?.parse::<u64>().ok()?;
    Some(avail_kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_progress_parser_continue_and_end() {
        let mut parser = ProgressParser::new();
        let duration = 100.0;

        assert!(parser.feed_line("frame=120", duration).is_none());
        assert!(parser.feed_line("fps=48.5", duration).is_none());
        assert!(parser.feed_line("out_time_us=25000000", duration).is_none());
        assert!(parser.feed_line("speed=2.0x", duration).is_none());

        let snap = parser.feed_line("progress=continue", duration).unwrap();
        assert!((snap.percent - 25.0).abs() < 0.01);
        assert!((snap.fps - 48.5).abs() < 0.01);
        assert!((snap.eta_sec.unwrap() - 37.5).abs() < 0.01);

        let end_snap = parser.feed_line("progress=end", duration).unwrap();
        assert_eq!(end_snap.percent, 100.0);
        assert_eq!(end_snap.eta_sec, Some(0.0));
    }

    #[test]
    fn test_progress_parser_hms_fallback_and_clamping() {
        let mut parser = ProgressParser::new();
        assert!(parser.feed_line("out_time=00:01:30.000000", 60.0).is_none());
        let snap = parser.feed_line("progress=continue", 60.0).unwrap();
        assert_eq!(snap.percent, 99.9);
        assert_eq!(snap.eta_sec, None);
    }
}
