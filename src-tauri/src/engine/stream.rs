use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::{watch, Mutex, Notify};
use uuid::Uuid;

use crate::engine::configure_background_command;
use crate::engine::hardware::probe_encoders;
use crate::engine::pipeline::{build_video_filter, compose_gpu_shader};
use crate::engine::sidecar::resolve_sidecars;
use crate::media::probe::{calculate_target_dimensions, probe_media};
use crate::types::{MediaInfo, StartStreamRequest, StreamBufferEvent, WatchSessionInfo};

pub const TS_PACKET_SIZE: usize = 188;
pub const TS_SYNC_BYTE: u8 = 0x47;
pub const DEFAULT_BUFFER_TARGET_SEC: f64 = 300.0;
pub const MIN_BUFFER_TARGET_SEC: f64 = 16.0;
pub const MAX_BUFFER_TARGET_SEC: f64 = 1800.0;
pub const MIN_SEGMENT_DURATION_SEC: f64 = 3.5;
pub const PRUNE_BEHIND_SEC: f64 = 120.0;
pub const MIN_TARGET_DURATION_SEC: u32 = 6;

const MAX_SEGMENT_BYTES: usize = 64 * 1024 * 1024;
const PTS_MODULO: u64 = 1 << 33;
const PLAYLIST_WAIT_TIMEOUT: Duration = Duration::from_secs(20);
const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HTTP_HEADER_BYTES: usize = 8192;

const LIVE_H264_ENCODER_PRIORITY: &[&str] = &[
    "h264_nvenc",
    "h264_amf",
    "h264_qsv",
    "h264_vaapi",
    "libx264",
];

#[derive(Debug, Clone, PartialEq)]
pub struct HlsSegment {
    pub index: u64,
    pub filename: String,
    pub start_sec: f64,
    pub duration_sec: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedTsPacket {
    pub pid: u16,
    pub pusi: bool,
    pub rai: bool,
    pub payload_offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HttpRoute {
    Playlist { token: String },
    Segment { token: String, filename: String },
    Subtitles { token: String },
}

struct StreamRuntime {
    session_id: String,
    token: String,
    session_dir: PathBuf,
    has_subtitles: bool,
    start_sec: f64,
    duration_sec: f64,
    playback_sec: f64,
    buffered_until_sec: f64,
    buffer_target_sec: f64,
    fps: f64,
    next_seg_index: u64,
    media_sequence: u64,
    segments: VecDeque<HlsSegment>,
    eof: bool,
    stopped: bool,
    error: Option<String>,
}

struct ActiveSessionMeta {
    session_id: String,
    token: String,
    session_dir: PathBuf,
    has_subtitles: bool,
    media: MediaInfo,
    request: StartStreamRequest,
    resource_dir: Option<PathBuf>,
    ffmpeg_path: String,
    has_libplacebo: bool,
    h264_encoder: String,
    target_width: u32,
    target_height: u32,
    generation: u64,
}

struct StreamWorkerHandle {
    cancel_tx: watch::Sender<bool>,
    wake_notify: Arc<Notify>,
    playlist_notify: Arc<Notify>,
    join_handle: JoinHandle<()>,
}

struct SharedState {
    port: Mutex<Option<u16>>,
    lifecycle_lock: Mutex<()>,
    runtime: Mutex<Option<StreamRuntime>>,
    meta: Mutex<Option<ActiveSessionMeta>>,
    worker: Mutex<Option<StreamWorkerHandle>>,
    playlist_notify: Arc<Notify>,
}

/// Manages a loopback HTTP HLS rolling-buffer streamer (`127.0.0.1:0`) with
/// real-time FFmpeg `libplacebo` + CAS GPU transcoding, MPEG-TS segmentation,
/// pipe backpressure throttling, and automatic segment pruning.
#[derive(Clone)]
pub struct StreamManager {
    shared: Arc<SharedState>,
}

impl Default for StreamManager {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamManager {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(SharedState {
                port: Mutex::new(None),
                lifecycle_lock: Mutex::new(()),
                runtime: Mutex::new(None),
                meta: Mutex::new(None),
                worker: Mutex::new(None),
                playlist_notify: Arc::new(Notify::new()),
            }),
        }
    }

    async fn ensure_server_started(&self) -> Result<u16, String> {
        let mut port_guard = self.shared.port.lock().await;
        if let Some(p) = *port_guard {
            return Ok(p);
        }

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Failed to bind loopback streaming server: {e}"))?;
        let local_addr: SocketAddr = listener
            .local_addr()
            .map_err(|e| format!("Failed to query streaming server port: {e}"))?;
        let port = local_addr.port();

        let shared_clone = Arc::clone(&self.shared);
        tauri::async_runtime::spawn(async move {
            run_http_accept_loop(listener, shared_clone).await;
        });

        *port_guard = Some(port);
        Ok(port)
    }

    /// Start a new watch session, stopping any prior session and cleaning its temporary directory.
    pub async fn start_stream(
        &self,
        app: &AppHandle,
        req: StartStreamRequest,
        resource_dir: Option<PathBuf>,
    ) -> Result<WatchSessionInfo, String> {
        if req.input_path.trim().is_empty() {
            return Err("Input path must not be empty".to_string());
        }
        if !req.start_sec.is_finite() || req.start_sec < 0.0 {
            return Err("Start timestamp must be a non-negative finite number".to_string());
        }

        let _lifecycle = self.shared.lifecycle_lock.lock().await;
        let port = self.ensure_server_started().await?;

        self.stop_active_internal(Some(app), true).await;

        let sidecars = resolve_sidecars(resource_dir.as_deref()).await?;
        let media = probe_media(&sidecars.ffprobe, &req.input_path).await?;
        let (target_w, target_h) =
            calculate_target_dimensions(media.width, media.height, req.target.height())?;

        let session_id = Uuid::new_v4().to_string();
        let token = Uuid::new_v4().simple().to_string();
        let session_dir = std::env::temp_dir()
            .join("scale-it")
            .join("streams")
            .join(&session_id);
        let _ = tokio::fs::remove_dir_all(&session_dir).await;
        tokio::fs::create_dir_all(&session_dir)
            .await
            .map_err(|e| format!("Failed to create stream session directory: {e}"))?;

        let subs_path = session_dir.join("subs.vtt");
        let (supported_encoders, has_subtitles) = tokio::join!(
            probe_encoders(&sidecars.ffmpeg),
            extract_webvtt_subtitles(&sidecars.ffmpeg, &req.input_path, media.subtitle_streams, &subs_path)
        );

        let h264_encoder = select_best_live_h264_encoder(&supported_encoders)
            .ok_or_else(|| "No supported H.264 encoder available for live HLS streaming".to_string())?
            .to_string();

        let start_sec = clamp_seek_target(req.start_sec, media.duration_sec);
        let buffer_target_sec = normalize_buffer_target(req.buffer_target_sec);

        let cache_dir = std::env::temp_dir().join("scale-it").join("shader-cache");
        let _ = tokio::fs::create_dir_all(&cache_dir).await;
        let shader_path = if sidecars.has_libplacebo {
            compose_gpu_shader(req.preset, resource_dir.as_deref(), &cache_dir)?
        } else {
            None
        };

        let ffmpeg_args = build_live_stream_ffmpeg_args(
            &req.input_path,
            start_sec,
            target_w,
            target_h,
            shader_path.as_deref(),
            Some(&cache_dir),
            sidecars.has_libplacebo,
            &h264_encoder,
        )?;

        {
            let mut rt_guard = self.shared.runtime.lock().await;
            *rt_guard = Some(StreamRuntime {
                session_id: session_id.clone(),
                token: token.clone(),
                session_dir: session_dir.clone(),
                has_subtitles,
                start_sec,
                duration_sec: media.duration_sec,
                playback_sec: start_sec,
                buffered_until_sec: start_sec,
                buffer_target_sec,
                fps: 0.0,
                next_seg_index: 0,
                media_sequence: 0,
                segments: VecDeque::new(),
                eof: false,
                stopped: false,
                error: None,
            });
        }

        {
            let mut meta_guard = self.shared.meta.lock().await;
            *meta_guard = Some(ActiveSessionMeta {
                session_id: session_id.clone(),
                token: token.clone(),
                session_dir: session_dir.clone(),
                has_subtitles,
                media: media.clone(),
                request: req,
                resource_dir,
                ffmpeg_path: sidecars.ffmpeg.clone(),
                has_libplacebo: sidecars.has_libplacebo,
                h264_encoder,
                target_width: target_w,
                target_height: target_h,
                generation: 0,
            });
        }

        self.spawn_worker(
            app.clone(),
            session_id.clone(),
            sidecars.ffmpeg,
            ffmpeg_args,
            session_dir,
            start_sec,
            media.fps,
            0,
        )
        .await;

        emit_stream_buffer(app, &session_id, start_sec, 0.0, 0.0, "buffering", None);

        Ok(build_watch_session_info(
            port,
            &session_id,
            &token,
            has_subtitles,
            media.duration_sec,
            target_w,
            target_h,
            0,
        ))
    }

    /// Seek the active watch session to `target_sec`, restarting FFmpeg cleanly at the new position.
    pub async fn seek_stream(
        &self,
        app: &AppHandle,
        session_id: &str,
        target_sec: f64,
    ) -> Result<WatchSessionInfo, String> {
        if !target_sec.is_finite() || target_sec < 0.0 {
            return Err("Seek target must be a non-negative finite number".to_string());
        }

        let _lifecycle = self.shared.lifecycle_lock.lock().await;
        let port = self.ensure_server_started().await?;

        self.stop_worker_only().await;

        let (
            token,
            session_dir,
            has_subtitles,
            duration_sec,
            media_fps,
            ffmpeg_path,
            has_libplacebo,
            h264_encoder,
            target_w,
            target_h,
            preset,
            input_path,
            resource_dir,
            generation,
        ) = {
            let mut meta_guard = self.shared.meta.lock().await;
            let meta = meta_guard
                .as_mut()
                .ok_or_else(|| "No active watch stream session".to_string())?;
            if meta.session_id != session_id {
                return Err("Watch stream session is no longer active".to_string());
            }
            meta.generation += 1;
            (
                meta.token.clone(),
                meta.session_dir.clone(),
                meta.has_subtitles,
                meta.media.duration_sec,
                meta.media.fps,
                meta.ffmpeg_path.clone(),
                meta.has_libplacebo,
                meta.h264_encoder.clone(),
                meta.target_width,
                meta.target_height,
                meta.request.preset,
                meta.request.input_path.clone(),
                meta.resource_dir.clone(),
                meta.generation,
            )
        };

        let clamped_target = clamp_seek_target(target_sec, duration_sec);
        clean_segment_files(&session_dir).await;

        let cache_dir = std::env::temp_dir().join("scale-it").join("shader-cache");
        let _ = tokio::fs::create_dir_all(&cache_dir).await;
        let shader_path = if has_libplacebo {
            compose_gpu_shader(preset, resource_dir.as_deref(), &cache_dir)?
        } else {
            None
        };

        let ffmpeg_args = build_live_stream_ffmpeg_args(
            &input_path,
            clamped_target,
            target_w,
            target_h,
            shader_path.as_deref(),
            Some(&cache_dir),
            has_libplacebo,
            &h264_encoder,
        )?;

        let next_seg_index = {
            let mut rt_guard = self.shared.runtime.lock().await;
            let rt = rt_guard
                .as_mut()
                .ok_or_else(|| "Watch stream runtime unavailable".to_string())?;
            rt.start_sec = clamped_target;
            rt.playback_sec = clamped_target;
            rt.buffered_until_sec = clamped_target;
            rt.fps = 0.0;
            rt.segments.clear();
            rt.media_sequence = rt.next_seg_index;
            rt.eof = false;
            rt.stopped = false;
            rt.error = None;
            rt.next_seg_index
        };

        self.spawn_worker(
            app.clone(),
            session_id.to_string(),
            ffmpeg_path,
            ffmpeg_args,
            session_dir,
            clamped_target,
            media_fps,
            next_seg_index,
        )
        .await;

        emit_stream_buffer(app, session_id, clamped_target, 0.0, 0.0, "buffering", None);

        Ok(build_watch_session_info(
            port,
            session_id,
            &token,
            has_subtitles,
            duration_sec,
            target_w,
            target_h,
            generation,
        ))
    }

    /// Update the active session's playhead position, prune expired segments (>120s behind),
    /// and wake the throttled FFmpeg reader immediately if buffer headroom drops below target.
    pub async fn report_progress(
        &self,
        session_id: &str,
        playback_sec: f64,
        buffer_target_sec: Option<f64>,
    ) -> Result<(), String> {
        if !playback_sec.is_finite() || playback_sec < 0.0 {
            return Err("Playback position must be a non-negative finite number".to_string());
        }

        let (expired_paths, should_wake) = {
            let mut rt_guard = self.shared.runtime.lock().await;
            let Some(rt) = rt_guard.as_mut() else {
                return Ok(());
            };
            if rt.session_id != session_id || rt.stopped {
                return Ok(());
            }

            rt.playback_sec = playback_sec.max(rt.start_sec);
            if let Some(target) = buffer_target_sec {
                if target.is_finite() && target > 0.0 {
                    rt.buffer_target_sec = normalize_buffer_target(target);
                }
            }

            let expired = prune_expired_segments(&mut rt.segments, rt.playback_sec, 3);
            rt.media_sequence = rt.segments.front().map(|s| s.index).unwrap_or(rt.next_seg_index);
            let paths: Vec<PathBuf> = expired
                .into_iter()
                .map(|seg| rt.session_dir.join(seg.filename))
                .collect();

            let wake = !should_throttle(rt.buffered_until_sec, rt.playback_sec, rt.buffer_target_sec);
            (paths, wake)
        };

        for path in expired_paths {
            let _ = tokio::fs::remove_file(path).await;
        }

        if should_wake {
            let worker_guard = self.shared.worker.lock().await;
            if let Some(worker) = worker_guard.as_ref() {
                worker.wake_notify.notify_one();
            }
        }

        Ok(())
    }

    /// Update the rolling buffer target cap for the active session without altering playhead position.
    pub async fn set_buffer_target(&self, session_id: &str, buffer_target_sec: f64) {
        if !buffer_target_sec.is_finite() || buffer_target_sec <= 0.0 {
            return;
        }
        let should_wake = {
            let mut rt_guard = self.shared.runtime.lock().await;
            let Some(rt) = rt_guard.as_mut() else {
                return;
            };
            if rt.session_id != session_id || rt.stopped {
                return;
            }
            rt.buffer_target_sec = normalize_buffer_target(buffer_target_sec);
            !should_throttle(rt.buffered_until_sec, rt.playback_sec, rt.buffer_target_sec)
        };
        if should_wake {
            let worker_guard = self.shared.worker.lock().await;
            if let Some(worker) = worker_guard.as_ref() {
                worker.wake_notify.notify_one();
            }
        }
    }

    /// Stop a specific active watch session and delete its temporary files.
    pub async fn stop_stream(&self, session_id: &str) -> Result<(), String> {
        let _lifecycle = self.shared.lifecycle_lock.lock().await;
        let matches = {
            let meta_guard = self.shared.meta.lock().await;
            meta_guard
                .as_ref()
                .map(|m| m.session_id == session_id)
                .unwrap_or(false)
        };
        if matches {
            self.stop_active_internal(None, true).await;
        }
        Ok(())
    }

    /// Stop any active stream and clean up temporary stream storage on app shutdown.
    pub async fn shutdown(&self) {
        let _lifecycle = self.shared.lifecycle_lock.lock().await;
        self.stop_active_internal(None, true).await;
    }

    async fn stop_worker_only(&self) {
        let handle = {
            let mut guard = self.shared.worker.lock().await;
            guard.take()
        };
        if let Some(worker) = handle {
            let _ = worker.cancel_tx.send(true);
            worker.wake_notify.notify_waiters();
            worker.playlist_notify.notify_waiters();
            let _ = worker.join_handle.await;
        }
    }

    async fn stop_active_internal(&self, app: Option<&AppHandle>, remove_dir: bool) {
        {
            let mut rt_guard = self.shared.runtime.lock().await;
            if let Some(rt) = rt_guard.as_mut() {
                rt.stopped = true;
            }
        }

        self.stop_worker_only().await;

        let prev_rt = {
            let mut rt_guard = self.shared.runtime.lock().await;
            rt_guard.take()
        };
        let prev_meta = {
            let mut meta_guard = self.shared.meta.lock().await;
            meta_guard.take()
        };

        if let (Some(app_handle), Some(rt)) = (app, prev_rt.as_ref()) {
            emit_stream_buffer(
                app_handle,
                &rt.session_id,
                rt.buffered_until_sec,
                buffered_ahead_sec(rt.buffered_until_sec, rt.playback_sec),
                0.0,
                "stopped",
                None,
            );
        }

        if remove_dir {
            if let Some(meta) = prev_meta {
                let _ = tokio::fs::remove_dir_all(&meta.session_dir).await;
            } else if let Some(rt) = prev_rt {
                let _ = tokio::fs::remove_dir_all(&rt.session_dir).await;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_worker(
        &self,
        app: AppHandle,
        session_id: String,
        ffmpeg_path: String,
        ffmpeg_args: Vec<String>,
        session_dir: PathBuf,
        start_sec: f64,
        media_fps: f64,
        initial_seg_index: u64,
    ) {
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let wake_notify = Arc::new(Notify::new());
        let playlist_notify = Arc::clone(&self.shared.playlist_notify);

        let shared_clone = Arc::clone(&self.shared);
        let wake_clone = Arc::clone(&wake_notify);
        let playlist_clone = Arc::clone(&playlist_notify);

        let join_handle = tauri::async_runtime::spawn(async move {
            run_ffmpeg_ts_worker(
                app,
                shared_clone,
                session_id,
                ffmpeg_path,
                ffmpeg_args,
                session_dir,
                start_sec,
                media_fps,
                initial_seg_index,
                cancel_rx,
                wake_clone,
                playlist_clone,
            )
            .await;
        });

        let mut worker_guard = self.shared.worker.lock().await;
        *worker_guard = Some(StreamWorkerHandle {
            cancel_tx,
            wake_notify,
            playlist_notify,
            join_handle,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn build_watch_session_info(
    port: u16,
    session_id: &str,
    token: &str,
    has_subtitles: bool,
    duration_sec: f64,
    target_width: u32,
    target_height: u32,
    generation: u64,
) -> WatchSessionInfo {
    let playlist_url = if generation == 0 {
        format!("http://127.0.0.1:{port}/s/{token}/index.m3u8")
    } else {
        format!("http://127.0.0.1:{port}/s/{token}/index.m3u8?v={generation}")
    };
    let subtitles_url = if has_subtitles {
        Some(format!("http://127.0.0.1:{port}/s/{token}/subs.vtt"))
    } else {
        None
    };

    WatchSessionInfo {
        session_id: session_id.to_string(),
        playlist_url,
        subtitles_url,
        duration_sec,
        target_width,
        target_height,
    }
}

fn clamp_seek_target(target_sec: f64, duration_sec: f64) -> f64 {
    if !target_sec.is_finite() || target_sec <= 0.0 {
        return 0.0;
    }
    if duration_sec.is_finite() && duration_sec > 1.0 {
        target_sec.min(duration_sec - 0.5)
    } else {
        target_sec
    }
}

pub fn normalize_buffer_target(val: f64) -> f64 {
    if val.is_finite() && val > 0.0 {
        val.clamp(MIN_BUFFER_TARGET_SEC, MAX_BUFFER_TARGET_SEC)
    } else {
        DEFAULT_BUFFER_TARGET_SEC
    }
}

pub fn should_throttle(buffered_until_sec: f64, playback_sec: f64, buffer_target_sec: f64) -> bool {
    (buffered_until_sec - playback_sec) >= buffer_target_sec
}

pub fn buffered_ahead_sec(buffered_until_sec: f64, playback_sec: f64) -> f64 {
    (buffered_until_sec - playback_sec).max(0.0)
}

/// Prune completed segments that ended more than `PRUNE_BEHIND_SEC` (120s) behind `playback_sec`,
/// always preserving at least `min_keep` newest segments.
pub fn prune_expired_segments(
    segments: &mut VecDeque<HlsSegment>,
    playback_sec: f64,
    min_keep: usize,
) -> Vec<HlsSegment> {
    let mut removed = Vec::new();
    while segments.len() > min_keep {
        let Some(front) = segments.front() else {
            break;
        };
        if (front.start_sec + front.duration_sec + PRUNE_BEHIND_SEC) < playback_sec {
            if let Some(popped) = segments.pop_front() {
                removed.push(popped);
            }
        } else {
            break;
        }
    }
    removed
}

/// Format a sliding-window HLS m3u8 playlist (omits `#EXT-X-PLAYLIST-TYPE:EVENT` so
/// `#EXT-X-MEDIA-SEQUENCE` can safely advance when older segments are pruned).
pub fn format_hls_playlist(segments: &[HlsSegment], media_sequence: u64, eof: bool) -> String {
    let max_dur = segments
        .iter()
        .map(|s| s.duration_sec.ceil().max(1.0) as u32)
        .max()
        .unwrap_or(MIN_TARGET_DURATION_SEC)
        .max(MIN_TARGET_DURATION_SEC);

    let mut out = format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{max_dur}\n#EXT-X-MEDIA-SEQUENCE:{media_sequence}\n"
    );

    for seg in segments {
        out.push_str(&format!("#EXTINF:{:.3},\n{}\n", seg.duration_sec, seg.filename));
    }

    if eof {
        out.push_str("#EXT-X-ENDLIST\n");
    }

    out
}

/// Select the highest-priority H.264 encoder for universal `hls.js` MSE playback.
pub fn select_best_live_h264_encoder(supported_encoders: &[String]) -> Option<&'static str> {
    LIVE_H264_ENCODER_PRIORITY
        .iter()
        .copied()
        .find(|candidate| supported_encoders.iter().any(|enc| enc == candidate))
}

pub fn select_live_pix_fmt(encoder: &str) -> &'static str {
    if encoder == "libx264" {
        "yuv420p"
    } else {
        "nv12"
    }
}

pub fn append_live_encoder_flags(args: &mut Vec<String>, encoder: &str) {
    args.push("-c:v".to_string());
    args.push(encoder.to_string());

    match encoder {
        "h264_nvenc" => {
            args.extend([
                "-preset".to_string(),
                "p4".to_string(),
                "-rc".to_string(),
                "vbr".to_string(),
                "-cq".to_string(),
                "21".to_string(),
            ]);
        }
        "h264_amf" => {
            args.extend([
                "-rc".to_string(),
                "cqp".to_string(),
                "-qp_i".to_string(),
                "21".to_string(),
                "-qp_p".to_string(),
                "21".to_string(),
            ]);
        }
        "h264_qsv" => {
            args.extend([
                "-preset".to_string(),
                "veryfast".to_string(),
                "-global_quality".to_string(),
                "21".to_string(),
            ]);
        }
        "h264_vaapi" => {
            args.extend(["-qp".to_string(), "21".to_string()]);
        }
        "libx264" => {
            args.extend([
                "-preset".to_string(),
                "veryfast".to_string(),
                "-crf".to_string(),
                "21".to_string(),
            ]);
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_live_stream_ffmpeg_args(
    input_path: &str,
    start_sec: f64,
    target_w: u32,
    target_h: u32,
    shader_path: Option<&Path>,
    shader_cache_dir: Option<&Path>,
    use_libplacebo: bool,
    encoder: &str,
) -> Result<Vec<String>, String> {
    if input_path.trim().is_empty() {
        return Err("Input path must not be empty".to_string());
    }
    if !LIVE_H264_ENCODER_PRIORITY.contains(&encoder) {
        return Err(format!("Unsupported live H.264 encoder: {encoder}"));
    }

    let pix_fmt = select_live_pix_fmt(encoder);
    let mut vf = build_video_filter(
        target_w,
        target_h,
        shader_path,
        shader_cache_dir,
        pix_fmt,
        use_libplacebo,
    );
    if encoder.ends_with("_vaapi") {
        vf.push_str(",hwupload");
    }

    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
    ];

    if encoder.ends_with("_nvenc") {
        args.push("-hwaccel".to_string());
        args.push("cuda".to_string());
    } else if encoder.ends_with("_vaapi") {
        args.push("-vaapi_device".to_string());
        args.push("/dev/dri/renderD128".to_string());
    }

    args.extend([
        "-ss".to_string(),
        format!("{start_sec:.3}"),
        "-i".to_string(),
        input_path.to_string(),
        "-vf".to_string(),
        vf,
        "-map".to_string(),
        "0:v:0".to_string(),
        "-map".to_string(),
        "0:a?".to_string(),
    ]);

    append_live_encoder_flags(&mut args, encoder);

    args.extend([
        "-g".to_string(),
        "60".to_string(),
        "-force_key_frames".to_string(),
        "expr:gte(t,n_forced*4)".to_string(),
        "-c:a".to_string(),
        "aac".to_string(),
        "-ac".to_string(),
        "2".to_string(),
        "-b:a".to_string(),
        "192k".to_string(),
        "-f".to_string(),
        "mpegts".to_string(),
        "pipe:1".to_string(),
    ]);

    Ok(args)
}

async fn extract_webvtt_subtitles(
    ffmpeg_path: &str,
    input_path: &str,
    subtitle_streams: u32,
    subs_output_path: &Path,
) -> bool {
    if subtitle_streams == 0 {
        return false;
    }

    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-i",
        input_path,
        "-map",
        "0:s:0",
        "-c:s",
        "webvtt",
    ]);
    cmd.arg(subs_output_path);
    configure_background_command(&mut cmd);

    let fut = cmd.output();
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(15), fut).await else {
        let _ = tokio::fs::remove_file(subs_output_path).await;
        return false;
    };

    if !output.status.success() {
        let _ = tokio::fs::remove_file(subs_output_path).await;
        return false;
    }

    match tokio::fs::metadata(subs_output_path).await {
        Ok(meta) if meta.len() > 0 => true,
        _ => {
            let _ = tokio::fs::remove_file(subs_output_path).await;
            false
        }
    }
}

async fn clean_segment_files(session_dir: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(session_dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with("seg_")
            && (name_str.ends_with(".ts") || name_str.ends_with(".ts.tmp"))
        {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

/// Parse an MPEG-TS 188-byte packet header.
pub fn parse_ts_packet_header(pkt: &[u8]) -> Option<ParsedTsPacket> {
    if pkt.len() != TS_PACKET_SIZE || pkt[0] != TS_SYNC_BYTE {
        return None;
    }

    let pusi = (pkt[1] & 0x40) != 0;
    let pid = (((pkt[1] & 0x1F) as u16) << 8) | (pkt[2] as u16);
    let afc = (pkt[3] >> 4) & 0x03;

    let mut rai = false;
    let payload_offset = match afc {
        1 => Some(4),
        3 => {
            let afl = pkt[4] as usize;
            if afl > 0 {
                rai = (pkt[5] & 0x40) != 0;
            }
            let off = 5 + afl;
            if off < TS_PACKET_SIZE {
                Some(off)
            } else {
                None
            }
        }
        2 => {
            let afl = pkt[4] as usize;
            if afl > 0 {
                rai = (pkt[5] & 0x40) != 0;
            }
            None
        }
        _ => None,
    };

    Some(ParsedTsPacket {
        pid,
        pusi,
        rai,
        payload_offset,
    })
}

/// Parse PAT (`PID 0x0000`) to extract the first non-zero program's PMT PID.
pub fn parse_pat_pmt_pid(pkt: &[u8]) -> Option<u16> {
    let hdr = parse_ts_packet_header(pkt)?;
    if hdr.pid != 0x0000 || !hdr.pusi {
        return None;
    }
    let payload = &pkt[hdr.payload_offset?..];
    let pointer = *payload.first()? as usize;
    let sec = payload.get(1 + pointer..)?;
    if sec.len() < 12 || sec[0] != 0x00 {
        return None;
    }
    let section_len = (((sec[1] & 0x0F) as usize) << 8) | (sec[2] as usize);
    let section_end = (3 + section_len).min(sec.len());
    if section_end < 12 {
        return None;
    }
    let programs_end = section_end - 4;
    let mut pos = 8;
    while pos + 4 <= programs_end {
        let program_number = ((sec[pos] as u16) << 8) | (sec[pos + 1] as u16);
        let pid = (((sec[pos + 2] & 0x1F) as u16) << 8) | (sec[pos + 3] as u16);
        if program_number != 0 {
            return Some(pid);
        }
        pos += 4;
    }
    None
}

/// Parse PMT (`PID == pmt_pid`) to extract the first video elementary stream PID.
pub fn parse_pmt_video_pid(pkt: &[u8], pmt_pid: u16) -> Option<u16> {
    let hdr = parse_ts_packet_header(pkt)?;
    if hdr.pid != pmt_pid || !hdr.pusi {
        return None;
    }
    let payload = &pkt[hdr.payload_offset?..];
    let pointer = *payload.first()? as usize;
    let sec = payload.get(1 + pointer..)?;
    if sec.len() < 16 || sec[0] != 0x02 {
        return None;
    }
    let section_len = (((sec[1] & 0x0F) as usize) << 8) | (sec[2] as usize);
    let section_end = (3 + section_len).min(sec.len());
    if section_end < 16 {
        return None;
    }
    let program_info_len = (((sec[10] & 0x0F) as usize) << 8) | (sec[11] as usize);
    let es_end = section_end - 4;
    let mut pos = 12 + program_info_len;
    while pos + 5 <= es_end {
        let stream_type = sec[pos];
        let elementary_pid = (((sec[pos + 1] & 0x1F) as u16) << 8) | (sec[pos + 2] as u16);
        let es_info_len = (((sec[pos + 3] & 0x0F) as usize) << 8) | (sec[pos + 4] as usize);
        if matches!(stream_type, 0x01 | 0x02 | 0x10 | 0x1B | 0x24 | 0xEA) {
            return Some(elementary_pid);
        }
        pos += 5 + es_info_len;
    }
    None
}

/// Extract a 33-bit 90kHz PTS value from a PES-start MPEG-TS packet.
pub fn parse_pes_pts(pkt: &[u8]) -> Option<u64> {
    let hdr = parse_ts_packet_header(pkt)?;
    if !hdr.pusi {
        return None;
    }
    let payload = &pkt[hdr.payload_offset?..];
    if payload.len() < 14 || payload[0] != 0x00 || payload[1] != 0x00 || payload[2] != 0x01 {
        return None;
    }
    let stream_id = payload[3];
    if matches!(
        stream_id,
        0xBC | 0xBE | 0xBF | 0xF0 | 0xF1 | 0xF2 | 0xF8 | 0xFF
    ) {
        return None;
    }
    let pts_dts_flags = payload[7] & 0xC0;
    if pts_dts_flags == 0x80 || pts_dts_flags == 0xC0 {
        let p = &payload[9..14];
        if (p[0] & 0x01) == 0 || (p[2] & 0x01) == 0 || (p[4] & 0x01) == 0 {
            return None;
        }
        let pts = (((p[0] as u64) & 0x0E) << 29)
            | ((p[1] as u64) << 22)
            | (((p[2] as u64) & 0xFE) << 14)
            | ((p[3] as u64) << 7)
            | ((p[4] as u64) >> 1);
        return Some(pts);
    }
    None
}

/// Compute elapsed seconds between two 90kHz PTS values, accounting for 33-bit rollover.
pub fn pts_diff_sec(later_pts: u64, base_pts: u64) -> f64 {
    let delta = if later_pts >= base_pts {
        later_pts - base_pts
    } else if base_pts - later_pts > (PTS_MODULO / 2) {
        (PTS_MODULO - base_pts) + later_pts
    } else {
        0
    };
    delta as f64 / 90_000.0
}

#[allow(clippy::too_many_arguments)]
async fn run_ffmpeg_ts_worker(
    app: AppHandle,
    shared: Arc<SharedState>,
    session_id: String,
    ffmpeg_path: String,
    ffmpeg_args: Vec<String>,
    session_dir: PathBuf,
    start_sec: f64,
    media_fps: f64,
    initial_seg_index: u64,
    mut cancel_rx: watch::Receiver<bool>,
    wake_notify: Arc<Notify>,
    playlist_notify: Arc<Notify>,
) {
    let mut cmd = Command::new(&ffmpeg_path);
    cmd.args(&ffmpeg_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_background_command(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("Failed to start live stream encoder: {e}");
            mark_stream_error(&app, &shared, &playlist_notify, &session_id, msg).await;
            return;
        }
    };

    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill().await;
        let _ = child.wait().await;
        mark_stream_error(
            &app,
            &shared,
            &playlist_notify,
            &session_id,
            "Failed to capture FFmpeg stdout pipe".to_string(),
        )
        .await;
        return;
    };

    let stderr = child.stderr.take();
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let mut tmp = [0u8; 4096];
            while let Ok(n) = err.read(&mut tmp).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&tmp[..n]);
                buf.push_str(&text);
                if buf.len() > 8192 {
                    let keep_from = buf.len() - 4096;
                    if let Some(idx) = buf.char_indices().find(|(i, _)| *i >= keep_from).map(|(i, _)| i) {
                        buf.drain(..idx);
                    }
                }
            }
        }
        buf
    });

    let effective_fps = if media_fps.is_finite() && media_fps > 0.0 {
        media_fps
    } else {
        24.0
    };
    let frame_step_sec = 1.0 / effective_fps;

    let mut pending = Vec::<u8>::with_capacity(64 * 1024);
    let mut read_buf = vec![0u8; 64 * 1024];
    let mut seg_buf = Vec::<u8>::with_capacity(2 * 1024 * 1024);

    let mut pmt_pid: Option<u16> = None;
    let mut video_pid: Option<u16> = None;
    let mut last_pat_pkt: Option<[u8; TS_PACKET_SIZE]> = None;
    let mut last_pmt_pkt: Option<[u8; TS_PACKET_SIZE]> = None;

    let mut base_pts: Option<u64> = None;
    let mut seg_start_rel_sec: f64 = 0.0;
    let mut last_rel_sec: f64 = 0.0;
    let mut next_seg_index = initial_seg_index;
    let mut active_seg_wall_start = Instant::now();
    let mut seg_start_frame_sec = 0.0_f64;
    let mut last_emit_instant = Instant::now();
    let mut was_throttled = false;
    let mut has_ready_segment = false;

    loop {
        if *cancel_rx.borrow() {
            break;
        }

        // Pipe backpressure check BEFORE reading from FFmpeg stdout.
        loop {
            if *cancel_rx.borrow() {
                break;
            }
            let (throttle, buf_until, playback, fps_now) = {
                let rt_guard = shared.runtime.lock().await;
                match rt_guard.as_ref() {
                    Some(rt) if rt.session_id == session_id && !rt.stopped => (
                        should_throttle(rt.buffered_until_sec, rt.playback_sec, rt.buffer_target_sec),
                        rt.buffered_until_sec,
                        rt.playback_sec,
                        rt.fps,
                    ),
                    _ => (false, start_sec, start_sec, 0.0),
                }
            };

            if !throttle {
                if was_throttled {
                    was_throttled = false;
                    active_seg_wall_start = Instant::now();
                    seg_start_frame_sec = last_rel_sec;
                    let state_label = if has_ready_segment { "ready" } else { "buffering" };
                    emit_stream_buffer(
                        &app,
                        &session_id,
                        buf_until,
                        buffered_ahead_sec(buf_until, playback),
                        fps_now,
                        state_label,
                        None,
                    );
                }
                break;
            }

            if !was_throttled {
                was_throttled = true;
                emit_stream_buffer(
                    &app,
                    &session_id,
                    buf_until,
                    buffered_ahead_sec(buf_until, playback),
                    0.0,
                    "throttled",
                    None,
                );
            }

            tokio::select! {
                biased;
                _ = cancel_rx.changed() => break,
                _ = wake_notify.notified() => {},
            }
        }

        if *cancel_rx.borrow() {
            break;
        }

        let read_n = tokio::select! {
            biased;
            _ = cancel_rx.changed() => break,
            res = stdout.read(&mut read_buf) => match res {
                Ok(n) => n,
                Err(e) => {
                    let msg = format!("Stream pipe read error: {e}");
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    let _ = stderr_task.await;
                    mark_stream_error(&app, &shared, &playlist_notify, &session_id, msg).await;
                    return;
                }
            }
        };

        if read_n == 0 {
            break;
        }

        pending.extend_from_slice(&read_buf[..read_n]);

        let mut offset = 0usize;
        while pending.len().saturating_sub(offset) >= TS_PACKET_SIZE {
            if pending[offset] != TS_SYNC_BYTE {
                if let Some(sync_idx) = find_ts_sync(&pending[offset..]) {
                    offset += sync_idx;
                    if pending.len().saturating_sub(offset) < TS_PACKET_SIZE {
                        break;
                    }
                } else {
                    offset = pending.len();
                    break;
                }
            }

            let pkt = &pending[offset..offset + TS_PACKET_SIZE];
            offset += TS_PACKET_SIZE;

            let Some(hdr) = parse_ts_packet_header(pkt) else {
                continue;
            };

            if hdr.pid == 0x0000 {
                let mut arr = [0u8; TS_PACKET_SIZE];
                arr.copy_from_slice(pkt);
                last_pat_pkt = Some(arr);
                if let Some(found_pmt) = parse_pat_pmt_pid(pkt) {
                    pmt_pid = Some(found_pmt);
                }
            } else if Some(hdr.pid) == pmt_pid {
                let mut arr = [0u8; TS_PACKET_SIZE];
                arr.copy_from_slice(pkt);
                last_pmt_pkt = Some(arr);
                if let Some(found_vid) = parse_pmt_video_pid(pkt, hdr.pid) {
                    video_pid = Some(found_vid);
                }
            }

            let is_video_pkt = Some(hdr.pid) == video_pid
                || (video_pid.is_none() && hdr.pid == 0x0100);

            if is_video_pkt && hdr.pusi {
                if let Some(pts) = parse_pes_pts(pkt) {
                    let base = *base_pts.get_or_insert(pts);
                    let rel_sec = pts_diff_sec(pts, base);
                    if rel_sec > last_rel_sec {
                        last_rel_sec = rel_sec;
                    }

                    let seg_elapsed = rel_sec - seg_start_rel_sec;
                    let min_seg_dur = if next_seg_index == initial_seg_index {
                        1.8
                    } else {
                        MIN_SEGMENT_DURATION_SEC
                    };
                    let should_split = (hdr.rai && seg_elapsed >= min_seg_dur)
                        || seg_buf.len() >= MAX_SEGMENT_BYTES;

                    if should_split && !seg_buf.is_empty() {
                        let carried_prefix = extract_trailing_psi_packets(&mut seg_buf, pmt_pid);
                        let seg_dur = seg_elapsed.clamp(0.1, 30.0);

                        if write_and_publish_segment(
                            &app,
                            &shared,
                            &playlist_notify,
                            &session_id,
                            &session_dir,
                            next_seg_index,
                            start_sec + seg_start_rel_sec,
                            seg_dur,
                            start_sec + rel_sec,
                            &seg_buf,
                            effective_fps,
                            &mut active_seg_wall_start,
                            &mut seg_start_frame_sec,
                            rel_sec,
                        )
                        .await
                        {
                            has_ready_segment = true;
                            last_emit_instant = Instant::now();
                        }

                        next_seg_index += 1;
                        seg_start_rel_sec = rel_sec;
                        seg_buf.clear();

                        if !carried_prefix.is_empty() {
                            seg_buf.extend_from_slice(&carried_prefix);
                        } else {
                            if let Some(pat) = last_pat_pkt {
                                seg_buf.extend_from_slice(&pat);
                            }
                            if let Some(pmt) = last_pmt_pkt {
                                seg_buf.extend_from_slice(&pmt);
                            }
                        }
                    }
                }
            }

            if seg_buf.is_empty() && hdr.pid != 0x0000 {
                if let Some(pat) = last_pat_pkt {
                    seg_buf.extend_from_slice(&pat);
                }
                if let Some(pmt) = last_pmt_pkt {
                    seg_buf.extend_from_slice(&pmt);
                }
            }
            seg_buf.extend_from_slice(pkt);
        }

        if offset > 0 {
            pending.drain(..offset);
        }

        if last_emit_instant.elapsed() >= Duration::from_millis(500) {
            let elapsed_wall = active_seg_wall_start.elapsed().as_secs_f64().max(0.05);
            let fps_est = ((last_rel_sec - seg_start_frame_sec).max(0.0) * effective_fps) / elapsed_wall;
            let buf_until = start_sec + last_rel_sec;

            let (playback, state_str) = {
                let mut rt_guard = shared.runtime.lock().await;
                if let Some(rt) = rt_guard.as_mut() {
                    if rt.session_id == session_id && !rt.stopped {
                        rt.buffered_until_sec = rt.buffered_until_sec.max(buf_until);
                        rt.fps = fps_est;
                        (
                            rt.playback_sec,
                            if has_ready_segment { "ready" } else { "buffering" },
                        )
                    } else {
                        (start_sec, "stopped")
                    }
                } else {
                    (start_sec, "stopped")
                }
            };

            if state_str != "stopped" {
                emit_stream_buffer(
                    &app,
                    &session_id,
                    buf_until,
                    buffered_ahead_sec(buf_until, playback),
                    fps_est,
                    state_str,
                    None,
                );
                last_emit_instant = Instant::now();
            }
        }
    }

    if *cancel_rx.borrow() {
        let _ = child.kill().await;
        let _ = child.wait().await;
        let _ = stderr_task.await;
        return;
    }

    let status = child.wait().await;
    let err_text = stderr_task.await.unwrap_or_default();

    match status {
        Ok(exit) if exit.success() => {
            if !seg_buf.is_empty() {
                let final_dur = ((last_rel_sec - seg_start_rel_sec) + frame_step_sec).clamp(0.1, 30.0);
                let final_until = start_sec + last_rel_sec + frame_step_sec;
                write_and_publish_segment(
                    &app,
                    &shared,
                    &playlist_notify,
                    &session_id,
                    &session_dir,
                    next_seg_index,
                    start_sec + seg_start_rel_sec,
                    final_dur,
                    final_until,
                    &seg_buf,
                    effective_fps,
                    &mut active_seg_wall_start,
                    &mut seg_start_frame_sec,
                    last_rel_sec,
                )
                .await;
                next_seg_index += 1;
            }

            let (buf_until, playback, fps_now) = {
                let mut rt_guard = shared.runtime.lock().await;
                if let Some(rt) = rt_guard.as_mut() {
                    if rt.session_id == session_id {
                        rt.eof = true;
                        rt.next_seg_index = next_seg_index;
                        let target_until = if rt.duration_sec > 0.0 {
                            rt.duration_sec.max(rt.buffered_until_sec)
                        } else {
                            rt.buffered_until_sec
                        };
                        rt.buffered_until_sec = target_until;
                        (rt.buffered_until_sec, rt.playback_sec, rt.fps)
                    } else {
                        return;
                    }
                } else {
                    return;
                }
            };

            playlist_notify.notify_waiters();
            emit_stream_buffer(
                &app,
                &session_id,
                buf_until,
                buffered_ahead_sec(buf_until, playback),
                fps_now,
                "eof",
                None,
            );
        }
        Ok(exit) => {
            let tail = err_text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            let msg = if tail.is_empty() {
                format!("Live stream ffmpeg exited with status {exit}")
            } else {
                format!("Live stream failed: {tail}")
            };
            mark_stream_error(&app, &shared, &playlist_notify, &session_id, msg).await;
        }
        Err(e) => {
            mark_stream_error(
                &app,
                &shared,
                &playlist_notify,
                &session_id,
                format!("Failed waiting on live stream ffmpeg: {e}"),
            )
            .await;
        }
    }
}

fn find_ts_sync(buf: &[u8]) -> Option<usize> {
    for idx in 0..buf.len() {
        if buf[idx] == TS_SYNC_BYTE {
            if idx + TS_PACKET_SIZE < buf.len() {
                if buf[idx + TS_PACKET_SIZE] == TS_SYNC_BYTE {
                    return Some(idx);
                }
            } else {
                return Some(idx);
            }
        }
    }
    None
}

/// If FFmpeg wrote `[PAT]` + `[PMT]` immediately before the keyframe packet, move those trailing
/// PSI packets from the completed segment tail to the beginning of the new segment.
fn extract_trailing_psi_packets(seg_buf: &mut Vec<u8>, pmt_pid: Option<u16>) -> Vec<u8> {
    let mut prefix = Vec::new();
    if seg_buf.len() >= TS_PACKET_SIZE * 2 {
        let len = seg_buf.len();
        let pkt_a = &seg_buf[len - TS_PACKET_SIZE * 2..len - TS_PACKET_SIZE];
        let pkt_b = &seg_buf[len - TS_PACKET_SIZE..len];
        if let (Some(ha), Some(hb)) = (parse_ts_packet_header(pkt_a), parse_ts_packet_header(pkt_b))
        {
            if ha.pid == 0x0000 && Some(hb.pid) == pmt_pid {
                prefix.extend_from_slice(pkt_a);
                prefix.extend_from_slice(pkt_b);
                seg_buf.truncate(len - TS_PACKET_SIZE * 2);
                return prefix;
            }
        }
    }
    if seg_buf.len() >= TS_PACKET_SIZE {
        let len = seg_buf.len();
        let pkt_last = &seg_buf[len - TS_PACKET_SIZE..len];
        if let Some(h) = parse_ts_packet_header(pkt_last) {
            if h.pid == 0x0000 || Some(h.pid) == pmt_pid {
                prefix.extend_from_slice(pkt_last);
                seg_buf.truncate(len - TS_PACKET_SIZE);
            }
        }
    }
    prefix
}

#[allow(clippy::too_many_arguments)]
async fn write_and_publish_segment(
    app: &AppHandle,
    shared: &Arc<SharedState>,
    playlist_notify: &Arc<Notify>,
    session_id: &str,
    session_dir: &Path,
    seg_index: u64,
    seg_start_sec: f64,
    seg_dur_sec: f64,
    buffered_until_sec: f64,
    bytes: &[u8],
    effective_fps: f64,
    active_seg_wall_start: &mut Instant,
    seg_start_frame_sec: &mut f64,
    current_rel_sec: f64,
) -> bool {
    let filename = format!("seg_{seg_index:05}.ts");
    let tmp_path = session_dir.join(format!("{filename}.tmp"));
    let final_path = session_dir.join(&filename);

    if tokio::fs::write(&tmp_path, bytes).await.is_err() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return false;
    }
    if tokio::fs::rename(&tmp_path, &final_path).await.is_err() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return false;
    }

    let wall_elapsed = active_seg_wall_start.elapsed().as_secs_f64().max(0.05);
    let fps_est = ((current_rel_sec - *seg_start_frame_sec).max(0.0) * effective_fps) / wall_elapsed;
    *active_seg_wall_start = Instant::now();
    *seg_start_frame_sec = current_rel_sec;

    let (playback, clamped_until) = {
        let mut rt_guard = shared.runtime.lock().await;
        let Some(rt) = rt_guard.as_mut() else {
            return false;
        };
        if rt.session_id != session_id || rt.stopped {
            return false;
        }
        rt.segments.push_back(HlsSegment {
            index: seg_index,
            filename,
            start_sec: seg_start_sec,
            duration_sec: seg_dur_sec,
        });
        rt.next_seg_index = seg_index + 1;
        rt.media_sequence = rt.segments.front().map(|s| s.index).unwrap_or(rt.next_seg_index);
        let max_until = if rt.duration_sec > 0.0 {
            buffered_until_sec.min(rt.duration_sec)
        } else {
            buffered_until_sec
        };
        rt.buffered_until_sec = rt.buffered_until_sec.max(max_until);
        rt.fps = fps_est;
        (rt.playback_sec, rt.buffered_until_sec)
    };

    playlist_notify.notify_waiters();
    emit_stream_buffer(
        app,
        session_id,
        clamped_until,
        buffered_ahead_sec(clamped_until, playback),
        fps_est,
        "ready",
        None,
    );

    true
}

async fn mark_stream_error(
    app: &AppHandle,
    shared: &Arc<SharedState>,
    playlist_notify: &Arc<Notify>,
    session_id: &str,
    msg: String,
) {
    let (buf_until, playback) = {
        let mut rt_guard = shared.runtime.lock().await;
        if let Some(rt) = rt_guard.as_mut() {
            if rt.session_id == session_id && !rt.stopped {
                rt.error = Some(msg.clone());
                (rt.buffered_until_sec, rt.playback_sec)
            } else {
                return;
            }
        } else {
            return;
        }
    };

    playlist_notify.notify_waiters();
    emit_stream_buffer(
        app,
        session_id,
        buf_until,
        buffered_ahead_sec(buf_until, playback),
        0.0,
        "error",
        Some(msg),
    );
}

fn emit_stream_buffer(
    app: &AppHandle,
    session_id: &str,
    buffered_until_sec: f64,
    buffered_ahead_sec: f64,
    fps: f64,
    state: &str,
    error: Option<String>,
) {
    let payload = StreamBufferEvent {
        session_id: session_id.to_string(),
        buffered_until_sec,
        buffered_ahead_sec,
        fps,
        state: state.to_string(),
        error,
    };
    let _ = app.emit("stream-buffer", payload);
}

async fn run_http_accept_loop(listener: TcpListener, shared: Arc<SharedState>) {
    loop {
        match listener.accept().await {
            Ok((socket, _addr)) => {
                let shared_req = Arc::clone(&shared);
                tauri::async_runtime::spawn(async move {
                    handle_http_connection(socket, shared_req).await;
                });
            }
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

async fn handle_http_connection(mut socket: TcpStream, shared: Arc<SharedState>) {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];

    let read_res = tokio::time::timeout(HTTP_READ_TIMEOUT, async {
        loop {
            let n = socket.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= MAX_HTTP_HEADER_BYTES {
                break;
            }
        }
        Ok::<(), std::io::Error>(())
    })
    .await;

    if !matches!(read_res, Ok(Ok(()))) || buf.is_empty() {
        return;
    }

    let header_str = String::from_utf8_lossy(&buf);
    let Some(request_line) = header_str.lines().next() else {
        let _ = write_http_response(&mut socket, 400, "text/plain", b"Bad Request", true).await;
        return;
    };

    let mut parts = request_line.split_whitespace();
    let Some(method) = parts.next() else {
        let _ = write_http_response(&mut socket, 400, "text/plain", b"Bad Request", true).await;
        return;
    };
    let Some(raw_target) = parts.next() else {
        let _ = write_http_response(&mut socket, 400, "text/plain", b"Bad Request", true).await;
        return;
    };

    if method.eq_ignore_ascii_case("OPTIONS") {
        let resp = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: *\r\nConnection: close\r\n\r\n";
        let _ = socket.write_all(resp.as_bytes()).await;
        let _ = socket.shutdown().await;
        return;
    }

    let is_head = method.eq_ignore_ascii_case("HEAD");
    if !method.eq_ignore_ascii_case("GET") && !is_head {
        let _ = write_http_response(&mut socket, 405, "text/plain", b"Method Not Allowed", true)
            .await;
        return;
    }

    let Some(route) = parse_http_route(raw_target) else {
        let _ = write_http_response(&mut socket, 404, "text/plain", b"Not Found", true).await;
        return;
    };

    match route {
        HttpRoute::Playlist { token } => {
            serve_playlist(&mut socket, &shared, &token, is_head).await;
        }
        HttpRoute::Segment { token, filename } => {
            serve_segment(&mut socket, &shared, &token, &filename, is_head).await;
        }
        HttpRoute::Subtitles { token } => {
            serve_subtitles(&mut socket, &shared, &token, is_head).await;
        }
    }
}

async fn serve_playlist(
    socket: &mut TcpStream,
    shared: &Arc<SharedState>,
    token: &str,
    is_head: bool,
) {
    let deadline = Instant::now() + PLAYLIST_WAIT_TIMEOUT;
    loop {
        let notified = shared.playlist_notify.notified();
        enum PlaylistCheck {
            Ready(String),
            Wait,
            Error(String),
            NotFound,
        }

        let check = {
            let rt_guard = shared.runtime.lock().await;
            match rt_guard.as_ref() {
                Some(rt) if !rt.stopped && constant_time_eq(rt.token.as_bytes(), token.as_bytes()) => {
                    if !rt.segments.is_empty() || rt.eof {
                        let slice: Vec<HlsSegment> = rt.segments.iter().cloned().collect();
                        PlaylistCheck::Ready(format_hls_playlist(&slice, rt.media_sequence, rt.eof))
                    } else if let Some(err) = &rt.error {
                        PlaylistCheck::Error(err.clone())
                    } else {
                        PlaylistCheck::Wait
                    }
                }
                _ => PlaylistCheck::NotFound,
            }
        };

        match check {
            PlaylistCheck::Ready(m3u8) => {
                let len = m3u8.len();
                let body = if is_head { Vec::new() } else { m3u8.into_bytes() };
                let _ = write_http_response_with_len(
                    socket,
                    200,
                    "application/vnd.apple.mpegurl",
                    &body,
                    Some(len),
                )
                .await;
                return;
            }
            PlaylistCheck::Error(err) => {
                let body = if is_head { b"".as_slice() } else { err.as_bytes() };
                let _ = write_http_response(socket, 500, "text/plain", body, !is_head).await;
                return;
            }
            PlaylistCheck::NotFound => {
                let _ = write_http_response(socket, 404, "text/plain", b"Not Found", !is_head).await;
                return;
            }
            PlaylistCheck::Wait => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = write_http_response(
                        socket,
                        503,
                        "text/plain",
                        b"Stream buffering timeout",
                        !is_head,
                    )
                    .await;
                    return;
                }
                let _ = tokio::time::timeout(deadline - now, notified).await;
            }
        }
    }
}

async fn serve_segment(
    socket: &mut TcpStream,
    shared: &Arc<SharedState>,
    token: &str,
    filename: &str,
    is_head: bool,
) {
    let seg_path = {
        let rt_guard = shared.runtime.lock().await;
        match rt_guard.as_ref() {
            Some(rt) if !rt.stopped && constant_time_eq(rt.token.as_bytes(), token.as_bytes()) => {
                rt.session_dir.join(filename)
            }
            _ => {
                let _ = write_http_response(socket, 404, "text/plain", b"Not Found", !is_head).await;
                return;
            }
        }
    };

    match tokio::fs::read(&seg_path).await {
        Ok(bytes) => {
            let len = bytes.len();
            let body = if is_head { Vec::new() } else { bytes };
            let _ = write_http_response_with_len(
                socket,
                200,
                "video/mp2t",
                &body,
                if is_head { Some(len) } else { None },
            )
            .await;
        }
        Err(_) => {
            let _ = write_http_response(socket, 404, "text/plain", b"Not Found", !is_head).await;
        }
    }
}

async fn serve_subtitles(
    socket: &mut TcpStream,
    shared: &Arc<SharedState>,
    token: &str,
    is_head: bool,
) {
    let subs_path = {
        let rt_guard = shared.runtime.lock().await;
        match rt_guard.as_ref() {
            Some(rt)
                if !rt.stopped
                    && rt.has_subtitles
                    && constant_time_eq(rt.token.as_bytes(), token.as_bytes()) =>
            {
                rt.session_dir.join("subs.vtt")
            }
            _ => {
                let _ = write_http_response(socket, 404, "text/plain", b"Not Found", !is_head).await;
                return;
            }
        }
    };

    match tokio::fs::read(&subs_path).await {
        Ok(bytes) => {
            let len = bytes.len();
            let body = if is_head { Vec::new() } else { bytes };
            let _ = write_http_response_with_len(
                socket,
                200,
                "text/vtt; charset=utf-8",
                &body,
                if is_head { Some(len) } else { None },
            )
            .await;
        }
        Err(_) => {
            let _ = write_http_response(socket, 404, "text/plain", b"Not Found", !is_head).await;
        }
    }
}

async fn write_http_response(
    socket: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    send_body: bool,
) -> std::io::Result<()> {
    let payload = if send_body { body } else { b"" };
    write_http_response_with_len(socket, status, content_type, payload, Some(body.len())).await
}

async fn write_http_response_with_len(
    socket: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    override_len: Option<usize>,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let content_len = override_len.unwrap_or(body.len());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {content_len}\r\n\
         Cache-Control: no-store\r\n\
         Access-Control-Allow-Origin: *\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\r\n"
    );
    socket.write_all(header.as_bytes()).await?;
    if !body.is_empty() {
        socket.write_all(body).await?;
    }
    socket.flush().await?;
    let _ = socket.shutdown().await;
    Ok(())
}

fn parse_http_route(raw_target: &str) -> Option<HttpRoute> {
    let path = raw_target.split('?').next()?;
    let rest = path.strip_prefix("/s/")?;
    let (token, file) = rest.split_once('/')?;

    if token.is_empty() || !token.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if file.is_empty() || file.contains('/') || file.contains('\\') || file.contains("..") {
        return None;
    }

    match file {
        "index.m3u8" => Some(HttpRoute::Playlist {
            token: token.to_string(),
        }),
        "subs.vtt" => Some(HttpRoute::Subtitles {
            token: token.to_string(),
        }),
        _ => {
            let digits = file.strip_prefix("seg_")?.strip_suffix(".ts")?;
            if (1..=10).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit()) {
                Some(HttpRoute::Segment {
                    token: token.to_string(),
                    filename: file.to_string(),
                })
            } else {
                None
            }
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_ts_pat_packet(program_num: u16, pmt_pid: u16) -> [u8; TS_PACKET_SIZE] {
        let mut pkt = [0xFFu8; TS_PACKET_SIZE];
        pkt[0] = TS_SYNC_BYTE;
        pkt[1] = 0x40; // PUSI=1, PID=0x0000
        pkt[2] = 0x00;
        pkt[3] = 0x10; // payload only
        pkt[4] = 0x00; // pointer_field = 0
        // PAT section (16 bytes total before stuffing: 3 header + 5 rest + 4 program + 4 CRC)
        pkt[5] = 0x00; // table_id
        let section_len: u16 = 5 + 4 + 4; // 13
        pkt[6] = 0xB0 | ((section_len >> 8) as u8 & 0x0F);
        pkt[7] = (section_len & 0xFF) as u8;
        pkt[8] = 0x00;
        pkt[9] = 0x01; // ts_id
        pkt[10] = 0xC1;
        pkt[11] = 0x00; // section_number
        pkt[12] = 0x00; // last_section_number
        // Program entry at offset 5 + 8 = 13
        pkt[13] = (program_num >> 8) as u8;
        pkt[14] = (program_num & 0xFF) as u8;
        pkt[15] = 0xE0 | ((pmt_pid >> 8) as u8 & 0x1F);
        pkt[16] = (pmt_pid & 0xFF) as u8;
        pkt
    }

    fn build_ts_pmt_packet(pmt_pid: u16, video_pid: u16, audio_pid: u16) -> [u8; TS_PACKET_SIZE] {
        let mut pkt = [0xFFu8; TS_PACKET_SIZE];
        pkt[0] = TS_SYNC_BYTE;
        pkt[1] = 0x40 | ((pmt_pid >> 8) as u8 & 0x1F);
        pkt[2] = (pmt_pid & 0xFF) as u8;
        pkt[3] = 0x10; // payload only
        pkt[4] = 0x00; // pointer_field = 0
        pkt[5] = 0x02; // table_id = PMT
        let section_len: u16 = 9 + 5 + 5 + 4; // 23
        pkt[6] = 0xB0 | ((section_len >> 8) as u8 & 0x0F);
        pkt[7] = (section_len & 0xFF) as u8;
        pkt[8] = 0x00;
        pkt[9] = 0x01;
        pkt[10] = 0xC1;
        pkt[11] = 0x00;
        pkt[12] = 0x00;
        pkt[13] = 0xE0;
        pkt[14] = 0x00; // PCR PID
        pkt[15] = 0xF0;
        pkt[16] = 0x00; // program_info_length = 0
        // Audio stream first (0x0F)
        pkt[17] = 0x0F;
        pkt[18] = 0xE0 | ((audio_pid >> 8) as u8 & 0x1F);
        pkt[19] = (audio_pid & 0xFF) as u8;
        pkt[20] = 0xF0;
        pkt[21] = 0x00;
        // H.264 video stream (0x1B)
        pkt[22] = 0x1B;
        pkt[23] = 0xE0 | ((video_pid >> 8) as u8 & 0x1F);
        pkt[24] = (video_pid & 0xFF) as u8;
        pkt[25] = 0xF0;
        pkt[26] = 0x00;
        pkt
    }

    fn build_ts_pes_pts_packet(
        pid: u16,
        stream_id: u8,
        pts: u64,
        rai: bool,
    ) -> [u8; TS_PACKET_SIZE] {
        let mut pkt = [0x00u8; TS_PACKET_SIZE];
        pkt[0] = TS_SYNC_BYTE;
        pkt[1] = 0x40 | ((pid >> 8) as u8 & 0x1F);
        pkt[2] = (pid & 0xFF) as u8;
        pkt[3] = 0x30; // adaptation field + payload
        pkt[4] = 0x01; // adaptation_field_length = 1
        pkt[5] = if rai { 0x40 } else { 0x00 };

        // PES header at offset 6
        pkt[6] = 0x00;
        pkt[7] = 0x00;
        pkt[8] = 0x01;
        pkt[9] = stream_id;
        pkt[10] = 0x00;
        pkt[11] = 0x00;
        pkt[12] = 0x80;
        pkt[13] = 0x80; // PTS only
        pkt[14] = 0x05; // PES header data length

        // Encode 33-bit PTS
        pkt[15] = 0x20 | ((((pts >> 30) & 0x07) as u8) << 1) | 0x01;
        pkt[16] = ((pts >> 22) & 0xFF) as u8;
        pkt[17] = ((((pts >> 15) & 0x7F) as u8) << 1) | 0x01;
        pkt[18] = ((pts >> 7) & 0xFF) as u8;
        pkt[19] = (((pts & 0x7F) as u8) << 1) | 0x01;
        pkt
    }

    #[test]
    fn test_mpegts_pat_pmt_and_90khz_pts_parsing() {
        let pat = build_ts_pat_packet(1, 0x1000);
        assert_eq!(parse_pat_pmt_pid(&pat), Some(0x1000));

        let pmt = build_ts_pmt_packet(0x1000, 0x0100, 0x0101);
        assert_eq!(parse_pmt_video_pid(&pmt, 0x1000), Some(0x0100));
        assert_eq!(parse_pmt_video_pid(&pmt, 0x0999), None);

        let expected_pts: u64 = 90_000 * 125 + 45_000; // 125.5s
        let vid_pkt = build_ts_pes_pts_packet(0x0100, 0xE0, expected_pts, true);
        let hdr = parse_ts_packet_header(&vid_pkt).unwrap();
        assert_eq!(hdr.pid, 0x0100);
        assert!(hdr.pusi);
        assert!(hdr.rai);
        assert_eq!(parse_pes_pts(&vid_pkt), Some(expected_pts));

        // 33-bit high PTS (> 2^32) + rollover check
        let high_pts: u64 = PTS_MODULO - 90_000; // 1s before rollover
        let wrap_pts: u64 = 180_000; // 2s after rollover
        let high_pkt = build_ts_pes_pts_packet(0x0100, 0xE0, high_pts, false);
        assert_eq!(parse_pes_pts(&high_pkt), Some(high_pts));
        assert!((pts_diff_sec(wrap_pts, high_pts) - 3.0).abs() < 0.001);

        // Corrupted sync byte rejected cleanly
        let mut bad_pkt = vid_pkt;
        bad_pkt[0] = 0x00;
        assert!(parse_ts_packet_header(&bad_pkt).is_none());
        assert!(parse_pes_pts(&bad_pkt).is_none());
    }

    #[test]
    fn test_format_hls_playlist_sliding_and_eof() {
        let segments = vec![
            HlsSegment {
                index: 5,
                filename: "seg_00005.ts".to_string(),
                start_sec: 20.0,
                duration_sec: 4.0,
            },
            HlsSegment {
                index: 6,
                filename: "seg_00006.ts".to_string(),
                start_sec: 24.0,
                duration_sec: 7.2,
            },
        ];

        let live_m3u8 = format_hls_playlist(&segments, 5, false);
        assert!(live_m3u8.contains("#EXTM3U\n"));
        assert!(live_m3u8.contains("#EXT-X-VERSION:3\n"));
        assert!(live_m3u8.contains("#EXT-X-TARGETDURATION:8\n"));
        assert!(live_m3u8.contains("#EXT-X-MEDIA-SEQUENCE:5\n"));
        assert!(live_m3u8.contains("#EXTINF:4.000,\nseg_00005.ts\n"));
        assert!(live_m3u8.contains("#EXTINF:7.200,\nseg_00006.ts\n"));
        assert!(!live_m3u8.contains("#EXT-X-ENDLIST"));
        assert!(!live_m3u8.contains("#EXT-X-PLAYLIST-TYPE:EVENT"));

        let eof_m3u8 = format_hls_playlist(&segments, 5, true);
        assert!(eof_m3u8.ends_with("#EXT-X-ENDLIST\n"));

        // Default min target duration >= 6 even for 4s segments
        let short_m3u8 = format_hls_playlist(&segments[..1], 0, false);
        assert!(short_m3u8.contains("#EXT-X-TARGETDURATION:6\n"));
    }

    #[test]
    fn test_buffer_throttle_window_math_and_segment_pruning() {
        assert_eq!(normalize_buffer_target(-5.0), DEFAULT_BUFFER_TARGET_SEC);
        assert_eq!(normalize_buffer_target(f64::NAN), DEFAULT_BUFFER_TARGET_SEC);
        assert_eq!(normalize_buffer_target(600.0), 600.0);

        assert!(should_throttle(300.0, 0.0, 300.0));
        assert!(should_throttle(450.0, 120.0, 300.0));
        assert!(!should_throttle(299.9, 0.0, 300.0));
        assert!(!should_throttle(419.5, 120.0, 300.0));
        assert!(should_throttle(700.0, 100.0, 600.0));
        assert_eq!(buffered_ahead_sec(50.0, 80.0), 0.0);
        assert_eq!(buffered_ahead_sec(320.0, 80.0), 240.0);

        // Segment pruning: retain segments within 120s behind playback_sec (and min_keep)
        let mut queue: VecDeque<HlsSegment> = (0..40)
            .map(|i| HlsSegment {
                index: i,
                filename: format!("seg_{i:05}.ts"),
                start_sec: i as f64 * 4.0,
                duration_sec: 4.0,
            })
            .collect();

        // Playhead at 140s: segments ending < 20s (indices 0..=3: end at 4, 8, 12, 16) are pruned
        let removed = prune_expired_segments(&mut queue, 140.0, 3);
        assert_eq!(removed.len(), 4);
        assert_eq!(removed[0].index, 0);
        assert_eq!(removed[3].index, 3);
        assert_eq!(queue.front().unwrap().index, 4);
    }

    #[test]
    fn test_live_encoder_selection_and_ffmpeg_args() {
        let supported = vec![
            "libx264".to_string(),
            "hevc_nvenc".to_string(),
            "h264_vaapi".to_string(),
            "h264_nvenc".to_string(),
        ];
        assert_eq!(
            select_best_live_h264_encoder(&supported),
            Some("h264_nvenc")
        );

        let amd_only = vec!["libx264".to_string(), "h264_amf".to_string()];
        assert_eq!(select_best_live_h264_encoder(&amd_only), Some("h264_amf"));

        let args = build_live_stream_ffmpeg_args(
            "/tmp/movie.mkv",
            42.5,
            3840,
            2160,
            Some(Path::new("/tmp/scaleit_Cinema.glsl")),
            Some(Path::new("/tmp/cache")),
            true,
            "h264_nvenc",
        )
        .unwrap();

        assert!(args.contains(&"-ss".to_string()));
        assert!(args.contains(&"42.500".to_string()));
        assert!(args.contains(&"h264_nvenc".to_string()));
        assert!(args.contains(&"mpegts".to_string()));
        assert!(args.contains(&"pipe:1".to_string()));
        assert!(args.contains(&"expr:gte(t,n_forced*4)".to_string()));
        let vf = args.iter().find(|a| a.starts_with("libplacebo=")).unwrap();
        assert!(vf.ends_with(":format=nv12"));
        assert!(!vf.contains(",cas="));
    }

    #[test]
    fn test_http_route_validation_and_constant_time_eq() {
        assert_eq!(
            parse_http_route("/s/abc123/index.m3u8?v=2"),
            Some(HttpRoute::Playlist {
                token: "abc123".to_string()
            })
        );
        assert_eq!(
            parse_http_route("/s/abc123/seg_00042.ts"),
            Some(HttpRoute::Segment {
                token: "abc123".to_string(),
                filename: "seg_00042.ts".to_string()
            })
        );
        assert_eq!(
            parse_http_route("/s/abc123/subs.vtt"),
            Some(HttpRoute::Subtitles {
                token: "abc123".to_string()
            })
        );
        assert!(parse_http_route("/s/../index.m3u8").is_none());
        assert!(parse_http_route("/s/abc123/../secret").is_none());
        assert!(parse_http_route("/s/abc123/seg_evil.ts").is_none());
        assert!(parse_http_route("/other/abc123/index.m3u8").is_none());

        assert!(constant_time_eq(b"deadbeef", b"deadbeef"));
        assert!(!constant_time_eq(b"deadbeef", b"deadbeee"));
        assert!(!constant_time_eq(b"short", b"longer"));
    }

    #[tokio::test]
    async fn test_loopback_http_server_enforces_token_and_serves_hls_assets() {
        let mgr = StreamManager::new();
        let port = mgr.ensure_server_started().await.unwrap();

        let dir = std::env::temp_dir().join(format!("scaleit_http_test_{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join("seg_00000.ts"), b"TS_DATA_000")
            .await
            .unwrap();
        tokio::fs::write(dir.join("subs.vtt"), b"WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nHi\n")
            .await
            .unwrap();

        let token = "testtoken12345".to_string();
        {
            let mut rt_guard = mgr.shared.runtime.lock().await;
            let mut segments = VecDeque::new();
            segments.push_back(HlsSegment {
                index: 0,
                filename: "seg_00000.ts".to_string(),
                start_sec: 0.0,
                duration_sec: 4.0,
            });
            *rt_guard = Some(StreamRuntime {
                session_id: "sess-1".to_string(),
                token: token.clone(),
                session_dir: dir.clone(),
                has_subtitles: true,
                start_sec: 0.0,
                duration_sec: 60.0,
                playback_sec: 0.0,
                buffered_until_sec: 4.0,
                buffer_target_sec: 300.0,
                fps: 60.0,
                next_seg_index: 1,
                media_sequence: 0,
                segments,
                eof: false,
                stopped: false,
                error: None,
            });
        }

        async fn http_get(port: u16, path: &str) -> String {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
            stream.write_all(req.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            stream.read_to_end(&mut out).await.unwrap();
            String::from_utf8_lossy(&out).to_string()
        }

        let bad = http_get(port, "/s/wrongtoken/index.m3u8").await;
        assert!(bad.starts_with("HTTP/1.1 404"));

        let m3u8 = http_get(port, &format!("/s/{token}/index.m3u8")).await;
        assert!(m3u8.starts_with("HTTP/1.1 200 OK"));
        assert!(m3u8.contains("Content-Type: application/vnd.apple.mpegurl"));
        assert!(m3u8.contains("Cache-Control: no-store"));
        assert!(m3u8.contains("Access-Control-Allow-Origin: *"));
        assert!(m3u8.contains("seg_00000.ts"));

        let seg = http_get(port, &format!("/s/{token}/seg_00000.ts")).await;
        assert!(seg.starts_with("HTTP/1.1 200 OK"));
        assert!(seg.contains("Content-Type: video/mp2t"));
        assert!(seg.ends_with("TS_DATA_000"));

        let subs = http_get(port, &format!("/s/{token}/subs.vtt")).await;
        assert!(subs.starts_with("HTTP/1.1 200 OK"));
        assert!(subs.contains("Content-Type: text/vtt; charset=utf-8"));
        assert!(subs.contains("WEBVTT"));

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
