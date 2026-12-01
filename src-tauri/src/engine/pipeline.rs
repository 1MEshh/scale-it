use std::path::{Path, PathBuf};

use crate::engine::sidecar::resolve_shader_path;
use crate::types::{
    MediaInfo, OutputContainer, QualityTier, UpscalePreset, UpscaleRequest,
};

const ALLOWED_ENCODERS: &[&str] = &[
    "hevc_nvenc",
    "h264_nvenc",
    "av1_nvenc",
    "hevc_vaapi",
    "h264_vaapi",
    "av1_vaapi",
    "hevc_amf",
    "h264_amf",
    "av1_amf",
    "hevc_qsv",
    "h264_qsv",
    "av1_qsv",
    "libx265",
    "libx264",
];

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub target_width: u32,
    pub target_height: u32,
    pub shader_path: Option<PathBuf>,
    pub shader_cache_dir: Option<PathBuf>,
    pub temp_output_path: PathBuf,
    pub use_libplacebo: bool,
}

/// Return the shader filename for a given `UpscalePreset`, or `None` for `Fast` / `DeepAi`.
pub fn shader_filename_for_preset(preset: UpscalePreset) -> Option<&'static str> {
    match preset {
        UpscalePreset::Cinema => Some("ArtCNN_C4F16.glsl"),
        UpscalePreset::Anime => Some("Anime4K_Upscale_CNN_x2_M.glsl"),
        UpscalePreset::Gaming => Some("FSRCNNX_x2_8-0-4-1.glsl"),
        UpscalePreset::Fast | UpscalePreset::DeepAi => None,
    }
}

/// Compose a GPU-resident `libplacebo` shader combining the preset's upscaler (if any) with `CAS_Sharp.glsl`.
/// Writes `scaleit_<Preset>.glsl` into `cache_dir` only when missing or content changes, or returns `CAS_Sharp.glsl` directly for `Fast`.
pub fn compose_gpu_shader(
    preset: UpscalePreset,
    resource_dir: Option<&Path>,
    cache_dir: &Path,
) -> Result<Option<PathBuf>, String> {
    let cas_path = resolve_shader_path("CAS_Sharp.glsl", resource_dir)?;
    let Some(upscaler_fname) = shader_filename_for_preset(preset) else {
        return Ok(Some(cas_path));
    };

    let upscaler_path = resolve_shader_path(upscaler_fname, resource_dir)?;
    let upscaler_src = std::fs::read_to_string(&upscaler_path)
        .map_err(|e| format!("Failed to read upscaler shader {}: {e}", upscaler_path.display()))?;
    let cas_src = std::fs::read_to_string(&cas_path)
        .map_err(|e| format!("Failed to read CAS shader {}: {e}", cas_path.display()))?;

    let composed = format!("{upscaler_src}\n\n{cas_src}");
    std::fs::create_dir_all(cache_dir)
        .map_err(|e| format!("Failed to create shader cache directory: {e}"))?;

    let composed_path = cache_dir.join(format!("scaleit_{preset:?}.glsl"));
    let needs_write = match std::fs::read_to_string(&composed_path) {
        Ok(existing) => existing != composed,
        Err(_) => true,
    };

    if needs_write {
        let tmp_path = cache_dir.join(format!(
            ".scaleit_{preset:?}.{}.tmp",
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&tmp_path, composed.as_bytes())
            .map_err(|e| format!("Failed to write composed shader: {e}"))?;
        if let Err(e) = std::fs::rename(&tmp_path, &composed_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("Failed to finalize composed shader: {e}"));
        }
    }

    Ok(Some(composed_path))
}

/// Map `QualityTier` to CQ/CRF integer value.
pub fn quality_to_cq(quality: QualityTier) -> u8 {
    match quality {
        QualityTier::Balanced => 24,
        QualityTier::High => 19,
        QualityTier::NearLossless => 14,
    }
}

/// Validate that the requested encoder is in the known safe allowlist.
pub fn validate_encoder(encoder: &str) -> Result<(), String> {
    if ALLOWED_ENCODERS.contains(&encoder) {
        Ok(())
    } else {
        Err(format!("Unsupported or unrecognized encoder: {encoder}"))
    }
}

/// Sanitize a job identifier to safe ASCII characters (`[A-Za-z0-9_-]`) for filenames and temp dirs.
pub fn sanitize_job_id(job_id: &str) -> String {
    let safe_id: String = job_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if safe_id.is_empty() {
        "tmp".to_string()
    } else {
        safe_id
    }
}

/// Build a temporary output path in the same directory as `output_path` while preserving
/// the container extension (`.mkv` or `.mp4`) so FFmpeg auto-detects the muxer.
pub fn build_temp_output_path(
    output_path: &str,
    container: OutputContainer,
    job_id: &str,
) -> Result<PathBuf, String> {
    let out = Path::new(output_path);
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let ext = match container {
        OutputContainer::Mkv => "mkv",
        OutputContainer::Mp4 => "mp4",
    };

    let suffix = sanitize_job_id(job_id);
    Ok(parent.join(format!(".scaleit.{suffix}.{ext}")))
}

/// Escape a filesystem path for use inside an FFmpeg filtergraph option value.
pub fn escape_ffmpeg_filter_path(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    normalized
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace(',', "\\,")
        .replace(';', "\\;")
}

/// Build the `libplacebo` (or `scale` fallback) video filter string keeping pixels GPU-resident via `:format=...`.
pub fn build_video_filter(
    target_w: u32,
    target_h: u32,
    shader_path: Option<&Path>,
    shader_cache_dir: Option<&Path>,
    output_pix_fmt: &str,
    use_libplacebo: bool,
) -> String {
    if !use_libplacebo {
        return format!(
            "scale={target_w}:{target_h}:flags=lanczos,cas=strength=0.45,format={output_pix_fmt}"
        );
    }

    let mut filter = format!("libplacebo=w={target_w}:h={target_h}:upscaler=ewa_lanczossharp");

    if let Some(shader) = shader_path {
        let escaped = escape_ffmpeg_filter_path(shader);
        filter.push_str(&format!(":custom_shader_path={escaped}"));
    }

    if let Some(cache_dir) = shader_cache_dir {
        let escaped = escape_ffmpeg_filter_path(cache_dir);
        filter.push_str(&format!(":shader_cache={escaped}"));
    }

    filter.push_str(&format!(":format={output_pix_fmt}"));
    filter
}

/// Append `-c:v <encoder>` and quality/preset flags for a validated encoder.
pub fn append_encoder_flags(args: &mut Vec<String>, encoder: &str, quality: QualityTier) {
    let cq = quality_to_cq(quality).to_string();

    args.push("-c:v".to_string());
    args.push(encoder.to_string());

    match encoder {
        "hevc_nvenc" | "h264_nvenc" | "av1_nvenc" => {
            args.extend([
                "-rc".to_string(),
                "vbr".to_string(),
                "-cq".to_string(),
                cq,
                "-preset".to_string(),
                "p4".to_string(),
            ]);
        }
        "hevc_amf" | "h264_amf" | "av1_amf" => {
            args.extend([
                "-rc".to_string(),
                "cqp".to_string(),
                "-qp_i".to_string(),
                cq.clone(),
                "-qp_p".to_string(),
                cq,
            ]);
        }
        "hevc_qsv" | "h264_qsv" | "av1_qsv" => {
            args.extend(["-global_quality".to_string(), cq]);
        }
        "hevc_vaapi" | "h264_vaapi" | "av1_vaapi" => {
            args.extend(["-qp".to_string(), cq]);
        }
        "libx265" | "libx264" => {
            args.extend([
                "-crf".to_string(),
                cq,
                "-preset".to_string(),
                "medium".to_string(),
            ]);
        }
        _ => {}
    }
}

/// Select the output pixel format compatible with both the source bit depth and target encoder.
pub fn select_output_pix_fmt(encoder: &str, media: &MediaInfo) -> &'static str {
    let want_10bit = media.bit_depth >= 10 || media.is_hdr10;
    match encoder {
        "hevc_nvenc" | "av1_nvenc" | "hevc_amf" | "av1_amf" | "hevc_qsv" | "av1_qsv" => {
            if want_10bit {
                "p010le"
            } else {
                "nv12"
            }
        }
        "h264_nvenc" | "h264_amf" | "h264_qsv" | "hevc_vaapi" | "h264_vaapi" | "av1_vaapi" => {
            "nv12"
        }
        "libx265" if want_10bit => "yuv420p10le",
        _ => "yuv420p",
    }
}

/// Build the complete `Vec<String>` argument list for `ffmpeg` (never shell-interpolated).
pub fn build_ffmpeg_args(
    req: &UpscaleRequest,
    media: &MediaInfo,
    cfg: &PipelineConfig,
) -> Result<Vec<String>, String> {
    validate_encoder(&req.encoder)?;

    if req.input_path.trim().is_empty() || req.output_path.trim().is_empty() {
        return Err("Input and output paths must not be empty".to_string());
    }

    let pix_fmt = select_output_pix_fmt(&req.encoder, media);
    let mut vf = build_video_filter(
        cfg.target_width,
        cfg.target_height,
        cfg.shader_path.as_deref(),
        cfg.shader_cache_dir.as_deref(),
        pix_fmt,
        cfg.use_libplacebo,
    );
    if req.encoder.ends_with("_vaapi") {
        vf.push_str(",hwupload");
    }

    let mut args = vec![
        "-hide_banner".to_string(),
        "-y".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
        "-nostats".to_string(),
    ];

    if req.encoder.ends_with("_nvenc") {
        args.push("-hwaccel".to_string());
        args.push("cuda".to_string());
    } else if req.encoder.ends_with("_vaapi") {
        args.push("-vaapi_device".to_string());
        args.push("/dev/dri/renderD128".to_string());
    }

    args.push("-i".to_string());
    args.push(req.input_path.clone());

    args.push("-vf".to_string());
    args.push(vf);

    // Stream preservation (explicitly omit data/timecode tracks that break MP4/MKV muxers)
    args.extend([
        "-map".to_string(),
        "0:v:0".to_string(),
        "-map".to_string(),
        "0:a?".to_string(),
        "-map".to_string(),
        "0:s?".to_string(),
        "-c:a".to_string(),
        "copy".to_string(),
        "-c:s".to_string(),
        "copy".to_string(),
        "-map_chapters".to_string(),
        "0".to_string(),
        "-fps_mode".to_string(),
        "passthrough".to_string(),
    ]);

    append_encoder_flags(&mut args, &req.encoder, req.quality);

    if req.container == OutputContainer::Mp4 {
        args.extend(["-movflags".to_string(), "+faststart".to_string()]);
    }

    args.push(cfg.temp_output_path.to_string_lossy().to_string());
    Ok(args)
}

/// Resolve a non-colliding output path, numbering duplicates (`stem (1).ext`, `stem (2).ext`, ...)
/// so existing exports are never overwritten and Windows renames never fail on existing destinations.
pub async fn resolve_unique_output_path(requested_path: &str) -> PathBuf {
    let base = PathBuf::from(requested_path);
    if !tokio::fs::try_exists(&base).await.unwrap_or(false) {
        return base;
    }

    let parent = base
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("output");
    let ext = base.extension().and_then(|e| e.to_str());

    for n in 1..10_000u32 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let candidate = parent.join(candidate_name);
        if !tokio::fs::try_exists(&candidate).await.unwrap_or(false) {
            return candidate;
        }
    }

    base
}

/// Verify `temp_path` exists and is non-empty, move it atomically (with copy fallback) to a unique
/// destination path, verify the finalized file on disk, and return its path string.
pub async fn finalize_verified_output(
    temp_path: &Path,
    requested_output_path: &str,
) -> Result<String, String> {
    let temp_meta = tokio::fs::metadata(temp_path)
        .await
        .map_err(|e| format!("Export temporary file missing: {e}"))?;
    if temp_meta.len() == 0 {
        let _ = tokio::fs::remove_file(temp_path).await;
        return Err("Encoder produced an empty 0-byte output file".to_string());
    }

    let final_path = resolve_unique_output_path(requested_output_path).await;
    if let Err(rename_err) = tokio::fs::rename(temp_path, &final_path).await {
        if let Err(copy_err) = tokio::fs::copy(temp_path, &final_path).await {
            let _ = tokio::fs::remove_file(temp_path).await;
            return Err(format!(
                "Failed to finalize output file (rename: {rename_err}; copy: {copy_err})"
            ));
        }
        let _ = tokio::fs::remove_file(temp_path).await;
    }

    let final_meta = tokio::fs::metadata(&final_path)
        .await
        .map_err(|e| format!("Final exported file verification failed: {e}"))?;
    if final_meta.len() == 0 {
        return Err("Final exported file is 0 bytes".to_string());
    }

    Ok(final_path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_media(bit_depth: u8, hdr10: bool) -> MediaInfo {
        MediaInfo {
            path: "/tmp/input.mkv".to_string(),
            file_name: "input.mkv".to_string(),
            width: 1280,
            height: 720,
            display_aspect_ratio: "16:9".to_string(),
            fps: 24.0,
            duration_sec: 10.0,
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
    fn test_build_ffmpeg_args_nvenc_cinema() {
        let req = UpscaleRequest {
            id: "job-123".to_string(),
            input_path: "/tmp/my movie (2024) [1080p].mkv".to_string(),
            output_path: "/tmp/out/my movie_4k.mkv".to_string(),
            target: crate::types::TargetResolution::P2160,
            preset: UpscalePreset::Cinema,
            quality: QualityTier::High,
            container: OutputContainer::Mkv,
            encoder: "hevc_nvenc".to_string(),
            gpu_id: 0,
        };
        let media = sample_media(10, true);
        let cfg = PipelineConfig {
            target_width: 3840,
            target_height: 2160,
            shader_path: Some(PathBuf::from("/shaders/ArtCNN_C4F16.glsl")),
            shader_cache_dir: Some(PathBuf::from("/tmp/cache")),
            temp_output_path: build_temp_output_path(
                &req.output_path,
                req.container,
                &req.id,
            )
            .unwrap(),
            use_libplacebo: true,
        };

        let args = build_ffmpeg_args(&req, &media, &cfg).unwrap();
        assert!(args.contains(&"-hwaccel".to_string()));
        assert!(args.contains(&"cuda".to_string()));
        assert!(!args.iter().any(|a| a.contains("init_hw_device")));
        assert!(!args.iter().any(|a| a.contains("colorspace=auto")));
        assert!(!args.iter().any(|a| a.contains("color_primaries=auto")));

        let vf = args.iter().find(|a| a.starts_with("libplacebo=")).unwrap();
        assert!(vf.contains("w=3840:h=2160:upscaler=ewa_lanczossharp"));
        assert!(vf.contains("custom_shader_path=/shaders/ArtCNN_C4F16.glsl"));
        assert!(vf.contains("shader_cache=/tmp/cache"));
        assert!(vf.ends_with(":format=p010le"));
        assert!(!vf.contains(",cas="));
        assert!(!vf.contains(",format="));

        let fallback_vf = build_video_filter(1920, 1080, None, None, "rgb24", false);
        assert_eq!(
            fallback_vf,
            "scale=1920:1080:flags=lanczos,cas=strength=0.45,format=rgb24"
        );

        assert!(args.contains(&"-cq".to_string()));
        assert!(args.contains(&"19".to_string()));
        assert!(args.contains(&"-preset".to_string()));
        assert!(args.contains(&"p4".to_string()));
        assert!(args.last().unwrap().ends_with(".scaleit.job-123.mkv"));
    }

    #[test]
    fn test_compose_gpu_shader_presets_and_caching() {
        let base = std::env::temp_dir().join(format!("scaleit_shader_compose_{}", uuid::Uuid::new_v4()));
        let res_shaders = base.join("resources").join("shaders");
        let cache_dir = base.join("cache");
        std::fs::create_dir_all(&res_shaders).unwrap();

        std::fs::write(res_shaders.join("CAS_Sharp.glsl"), "//!HOOK OUTPUT\nCAS_BODY\n").unwrap();
        std::fs::write(res_shaders.join("ArtCNN_C4F16.glsl"), "//!HOOK LUMA\nARTCNN\n").unwrap();
        std::fs::write(
            res_shaders.join("Anime4K_Upscale_CNN_x2_M.glsl"),
            "//!HOOK MAIN\nANIME4K\n",
        )
        .unwrap();
        std::fs::write(
            res_shaders.join("FSRCNNX_x2_8-0-4-1.glsl"),
            "//!HOOK LUMA\nFSRCNNX\n",
        )
        .unwrap();

        assert_eq!(shader_filename_for_preset(UpscalePreset::Cinema), Some("ArtCNN_C4F16.glsl"));
        assert_eq!(
            shader_filename_for_preset(UpscalePreset::Anime),
            Some("Anime4K_Upscale_CNN_x2_M.glsl")
        );
        assert_eq!(
            shader_filename_for_preset(UpscalePreset::Gaming),
            Some("FSRCNNX_x2_8-0-4-1.glsl")
        );
        assert_eq!(shader_filename_for_preset(UpscalePreset::Fast), None);
        assert_eq!(shader_filename_for_preset(UpscalePreset::DeepAi), None);

        let cinema_path = compose_gpu_shader(UpscalePreset::Cinema, Some(&base), &cache_dir)
            .unwrap()
            .unwrap();
        assert_eq!(cinema_path, cache_dir.join("scaleit_Cinema.glsl"));
        let cinema_src = std::fs::read_to_string(&cinema_path).unwrap();
        assert_eq!(cinema_src, "//!HOOK LUMA\nARTCNN\n\n\n//!HOOK OUTPUT\nCAS_BODY\n");

        // Second call when unchanged preserves the file
        let mtime_before = std::fs::metadata(&cinema_path).unwrap().modified().unwrap();
        let cinema_path_2 = compose_gpu_shader(UpscalePreset::Cinema, Some(&base), &cache_dir)
            .unwrap()
            .unwrap();
        assert_eq!(cinema_path_2, cinema_path);
        assert_eq!(
            std::fs::metadata(&cinema_path_2).unwrap().modified().unwrap(),
            mtime_before
        );

        let anime_path = compose_gpu_shader(UpscalePreset::Anime, Some(&base), &cache_dir)
            .unwrap()
            .unwrap();
        assert!(std::fs::read_to_string(&anime_path).unwrap().contains("ANIME4K"));

        let gaming_path = compose_gpu_shader(UpscalePreset::Gaming, Some(&base), &cache_dir)
            .unwrap()
            .unwrap();
        assert!(std::fs::read_to_string(&gaming_path).unwrap().contains("FSRCNNX"));

        let fast_path = compose_gpu_shader(UpscalePreset::Fast, Some(&base), &cache_dir)
            .unwrap()
            .unwrap();
        assert_eq!(fast_path, res_shaders.join("CAS_Sharp.glsl"));

        let deep_fallback = compose_gpu_shader(UpscalePreset::DeepAi, Some(&base), &cache_dir)
            .unwrap()
            .unwrap();
        assert_eq!(deep_fallback, res_shaders.join("CAS_Sharp.glsl"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_hostile_filenames_and_fast_preset() {
        let req = UpscaleRequest {
            id: "../evil;rm -rf /".to_string(),
            input_path: "/tmp/a'b;c:d,e & f.mp4".to_string(),
            output_path: "/tmp/out/a'b;c:d,e & f_2k.mp4".to_string(),
            target: crate::types::TargetResolution::P1440,
            preset: UpscalePreset::Fast,
            quality: QualityTier::Balanced,
            container: OutputContainer::Mp4,
            encoder: "libx264".to_string(),
            gpu_id: 0,
        };
        let media = sample_media(8, false);
        let cfg = PipelineConfig {
            target_width: 2560,
            target_height: 1440,
            shader_path: None,
            shader_cache_dir: None,
            temp_output_path: build_temp_output_path(
                &req.output_path,
                req.container,
                &req.id,
            )
            .unwrap(),
            use_libplacebo: true,
        };

        let args = build_ffmpeg_args(&req, &media, &cfg).unwrap();
        // Input path is passed verbatim as a single arg (no shell quoting/splitting)
        assert!(args.contains(&req.input_path));
        assert!(!args.contains(&"-hwaccel".to_string()));
        assert!(args.contains(&"-movflags".to_string()));
        assert!(args.contains(&"+faststart".to_string()));
        assert!(args.contains(&"-crf".to_string()));
        assert!(args.contains(&"24".to_string()));

        // Sanitized temp filename has no slashes or '..'
        let temp_name = cfg.temp_output_path.file_name().unwrap().to_str().unwrap();
        assert!(temp_name.starts_with(".scaleit."));
        assert!(temp_name.ends_with(".mp4"));
        assert!(!temp_name.contains('/'));
        assert!(!temp_name.contains(".."));
    }

    #[test]
    fn test_rejects_unknown_encoder() {
        let req = UpscaleRequest {
            id: "1".to_string(),
            input_path: "in.mp4".to_string(),
            output_path: "out.mp4".to_string(),
            target: crate::types::TargetResolution::P1080,
            preset: UpscalePreset::Fast,
            quality: QualityTier::NearLossless,
            container: OutputContainer::Mp4,
            encoder: "evil_encoder".to_string(),
            gpu_id: 0,
        };
        let media = sample_media(8, false);
        let cfg = PipelineConfig {
            target_width: 1920,
            target_height: 1080,
            shader_path: None,
            shader_cache_dir: None,
            temp_output_path: PathBuf::from(".scaleit.1.mp4"),
            use_libplacebo: true,
        };
        assert!(build_ffmpeg_args(&req, &media, &cfg).is_err());
    }

    #[test]
    fn test_escape_ffmpeg_filter_path_windows_and_colons() {
        let p = Path::new(r"C:\Program Files\Scale It\shaders\ArtCNN:v1.glsl");
        let escaped = escape_ffmpeg_filter_path(p);
        assert_eq!(
            escaped,
            "C\\:/Program Files/Scale It/shaders/ArtCNN\\:v1.glsl"
        );
    }

    #[tokio::test]
    async fn test_resolve_unique_output_path_and_finalize_verified_output() {
        let dir = std::env::temp_dir().join(format!("scaleit_test_{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();

        let existing = dir.join("clip_4k.mkv");
        tokio::fs::write(&existing, b"existing").await.unwrap();

        let unique = resolve_unique_output_path(existing.to_str().unwrap()).await;
        assert_eq!(unique, dir.join("clip_4k (1).mkv"));

        // 0-byte temp file must be rejected and removed
        let empty_tmp = dir.join(".scaleit.empty.mkv");
        tokio::fs::write(&empty_tmp, b"").await.unwrap();
        assert!(finalize_verified_output(&empty_tmp, existing.to_str().unwrap())
            .await
            .is_err());
        assert!(!empty_tmp.exists());

        // Non-empty temp file must finalize to numbered path and verify non-empty
        let valid_tmp = dir.join(".scaleit.valid.mkv");
        tokio::fs::write(&valid_tmp, b"valid-video-bytes").await.unwrap();
        let finalized = finalize_verified_output(&valid_tmp, existing.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(finalized, dir.join("clip_4k (1).mkv").to_string_lossy());
        assert!(Path::new(&finalized).exists());
        assert!(!valid_tmp.exists());

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
