use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TargetResolution {
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "2k")]
    P1440,
    #[serde(rename = "4k")]
    P2160,
}

impl TargetResolution {
    pub fn height(self) -> u32 {
        match self {
            Self::P1080 => 1080,
            Self::P1440 => 1440,
            Self::P2160 => 2160,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpscalePreset {
    Cinema,
    Anime,
    Gaming,
    Fast,
    DeepAi,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QualityTier {
    Balanced,
    High,
    NearLossless,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutputContainer {
    Mkv,
    Mp4,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuDevice {
    pub id: u32,
    pub name: String,
    pub vendor: String,
    pub discrete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemCapabilities {
    pub ffmpeg_path: String,
    pub ffprobe_path: String,
    pub has_libplacebo: bool,
    pub has_realesrgan: bool,
    pub realesrgan_path: Option<String>,
    pub gpus: Vec<GpuDevice>,
    pub selected_gpu_id: u32,
    pub supported_encoders: Vec<String>,
    pub selected_tier: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub path: String,
    pub file_name: String,
    pub width: u32,
    pub height: u32,
    pub display_aspect_ratio: String,
    pub fps: f64,
    pub duration_sec: f64,
    pub file_size_bytes: u64,
    pub codec: String,
    pub pix_fmt: String,
    pub bit_depth: u8,
    pub color_space: String,
    pub color_primaries: String,
    pub color_transfer: String,
    pub is_hdr10: bool,
    pub is_dolby_vision: bool,
    pub is_interlaced: bool,
    pub audio_streams: u32,
    pub subtitle_streams: u32,
    pub mp4_compatible: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpscaleRequest {
    pub id: String,
    pub input_path: String,
    pub output_path: String,
    pub target: TargetResolution,
    pub preset: UpscalePreset,
    pub quality: QualityTier,
    pub container: OutputContainer,
    pub encoder: String,
    pub gpu_id: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewResult {
    pub original_path: String,
    pub upscaled_path: String,
    pub render_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobProgressEvent {
    pub id: String,
    pub percent: f64,
    pub fps: f64,
    pub eta_sec: Option<f64>,
    pub status: String,
    pub output_path: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartStreamRequest {
    pub input_path: String,
    pub target: TargetResolution,
    pub preset: UpscalePreset,
    pub encoder: String,
    pub gpu_id: u32,
    pub start_sec: f64,
    pub buffer_target_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchSessionInfo {
    pub session_id: String,
    pub playlist_url: String,
    pub subtitles_url: Option<String>,
    pub duration_sec: f64,
    pub target_width: u32,
    pub target_height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamBufferEvent {
    pub session_id: String,
    pub buffered_until_sec: f64,
    pub buffered_ahead_sec: f64,
    pub fps: f64,
    pub state: String,
    pub error: Option<String>,
}
