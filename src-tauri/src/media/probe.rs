use std::path::Path;

use serde::Deserialize;
use tokio::process::Command;

use crate::engine::configure_background_command;
use crate::types::MediaInfo;

#[derive(Debug, Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    format: Option<FfprobeFormat>,
}

#[derive(Debug, Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
    size: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    codec_tag_string: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    display_aspect_ratio: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    pix_fmt: Option<String>,
    color_space: Option<String>,
    color_primaries: Option<String>,
    color_transfer: Option<String>,
    field_order: Option<String>,
    #[serde(default)]
    side_data_list: Vec<FfprobeSideData>,
}

#[derive(Debug, Deserialize)]
struct FfprobeSideData {
    side_data_type: Option<String>,
}

/// Probe a media file using `ffprobe` and return structured metadata.
pub async fn probe_media(ffprobe_path: &str, input_path: &str) -> Result<MediaInfo, String> {
    if input_path.trim().is_empty() {
        return Err("Input path cannot be empty".to_string());
    }

    let path = Path::new(input_path);
    if !path.is_file() {
        return Err(format!("Input file does not exist: {input_path}"));
    }

    let mut cmd = Command::new(ffprobe_path);
    cmd.args([
        "-v",
        "quiet",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        input_path,
    ]);
    let output = configure_background_command(&mut cmd)
        .output()
        .await
        .map_err(|e| format!("Failed to execute ffprobe: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "ffprobe failed with status {}: {}",
            output.status,
            stderr.trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut info = parse_ffprobe_json(&stdout, input_path)?;

    if info.file_size_bytes == 0 {
        if let Ok(meta) = tokio::fs::metadata(path).await {
            info.file_size_bytes = meta.len();
        }
    }

    Ok(info)
}

/// Parse raw `ffprobe` JSON output into a `MediaInfo` struct.
pub fn parse_ffprobe_json(json_str: &str, input_path: &str) -> Result<MediaInfo, String> {
    let parsed: FfprobeOutput =
        serde_json::from_str(json_str).map_err(|e| format!("Failed to parse ffprobe JSON: {e}"))?;

    let video = parsed
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video"))
        .ok_or_else(|| "No video stream found in media file".to_string())?;

    let width = video.width.unwrap_or(0);
    let height = video.height.unwrap_or(0);
    if width == 0 || height == 0 {
        return Err("Video stream has invalid zero dimensions".to_string());
    }

    let display_aspect_ratio = match video.display_aspect_ratio.as_deref() {
        Some(dar) if !dar.is_empty() && dar != "0:1" && dar != "N/A" => dar.to_string(),
        _ => compute_dar(width, height),
    };

    let fps = video
        .avg_frame_rate
        .as_deref()
        .and_then(parse_frame_rate)
        .filter(|&f| f > 0.0)
        .or_else(|| video.r_frame_rate.as_deref().and_then(parse_frame_rate))
        .unwrap_or(0.0);

    let duration_sec = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration.as_deref())
        .and_then(|d| d.parse::<f64>().ok())
        .or_else(|| {
            video
                .duration
                .as_deref()
                .and_then(|d| d.parse::<f64>().ok())
        })
        .filter(|d| d.is_finite() && *d >= 0.0)
        .unwrap_or(0.0);

    let file_size_bytes = parsed
        .format
        .as_ref()
        .and_then(|f| f.size.as_deref())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let codec = video
        .codec_name
        .as_deref()
        .unwrap_or("unknown")
        .to_string();
    let pix_fmt = video
        .pix_fmt
        .as_deref()
        .unwrap_or("unknown")
        .to_string();

    let pix_lower = pix_fmt.to_ascii_lowercase();
    let bit_depth = if pix_lower.contains("p010")
        || pix_lower.contains("10le")
        || pix_lower.contains("10be")
    {
        10
    } else {
        8
    };

    let color_space = non_empty_or(video.color_space.as_deref(), "unknown");
    let color_primaries = non_empty_or(video.color_primaries.as_deref(), "unknown");
    let color_transfer = non_empty_or(video.color_transfer.as_deref(), "unknown");

    let is_hdr10 = color_transfer.eq_ignore_ascii_case("smpte2084")
        && color_primaries.eq_ignore_ascii_case("bt2020");

    let has_dv_side_data = video.side_data_list.iter().any(|sd| {
        sd.side_data_type
            .as_deref()
            .map(|t| t.to_ascii_lowercase().contains("dolby vision"))
            .unwrap_or(false)
    });
    let has_dv_tag = video
        .codec_tag_string
        .as_deref()
        .map(|tag| {
            tag.eq_ignore_ascii_case("dvhe") || tag.eq_ignore_ascii_case("dvh1")
        })
        .unwrap_or(false);
    let is_dolby_vision = has_dv_side_data || has_dv_tag;

    let is_interlaced = video
        .field_order
        .as_deref()
        .map(|fo| {
            let fo_l = fo.to_ascii_lowercase();
            !fo_l.is_empty() && fo_l != "progressive" && fo_l != "unknown"
        })
        .unwrap_or(false);

    let audio_streams = parsed
        .streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("audio"))
        .count() as u32;

    let subtitle_list: Vec<&FfprobeStream> = parsed
        .streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("subtitle"))
        .collect();
    let subtitle_streams = subtitle_list.len() as u32;

    let mp4_compatible = !subtitle_list.iter().any(|s| {
        let cname = s
            .codec_name
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase();
        cname.contains("pgs")
            || cname == "ass"
            || cname == "ssa"
            || cname == "dvd_subtitle"
            || cname == "dvb_subtitle"
    });

    let file_name = Path::new(input_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();

    Ok(MediaInfo {
        path: input_path.to_string(),
        file_name,
        width,
        height,
        display_aspect_ratio,
        fps,
        duration_sec,
        file_size_bytes,
        codec,
        pix_fmt,
        bit_depth,
        color_space,
        color_primaries,
        color_transfer,
        is_hdr10,
        is_dolby_vision,
        is_interlaced,
        audio_streams,
        subtitle_streams,
        mp4_compatible,
    })
}

/// Compute target `(width, height)` preserving aspect ratio and rounding to even integers.
/// Returns `Err` if `target_h <= src_h` or source dimensions are zero.
pub fn calculate_target_dimensions(
    src_w: u32,
    src_h: u32,
    target_h: u32,
) -> Result<(u32, u32), String> {
    if src_w == 0 || src_h == 0 {
        return Err("Source dimensions must be greater than zero".to_string());
    }
    if target_h <= src_h {
        return Err(format!(
            "Target height ({target_h}) must be greater than source height ({src_h})"
        ));
    }

    let scale = target_h as f64 / src_h as f64;
    let raw_w = (src_w as f64 * scale).round() as u32;
    let even_w = ((raw_w + 1) & !1).max(2);
    let even_h = (target_h & !1).max(2);

    Ok((even_w, even_h))
}

fn non_empty_or(val: Option<&str>, default: &str) -> String {
    match val {
        Some(s) if !s.trim().is_empty() => s.to_string(),
        _ => default.to_string(),
    }
}

fn parse_frame_rate(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0/0" {
        return None;
    }
    if let Some((num_s, den_s)) = trimmed.split_once('/') {
        let num = num_s.parse::<f64>().ok()?;
        let den = den_s.parse::<f64>().ok()?;
        if den <= 0.0 || !num.is_finite() || !den.is_finite() {
            return None;
        }
        Some((num / den * 1000.0).round() / 1000.0)
    } else {
        let v = trimmed.parse::<f64>().ok()?;
        if v.is_finite() && v > 0.0 {
            Some(v)
        } else {
            None
        }
    }
}

fn compute_dar(w: u32, h: u32) -> String {
    let g = gcd(w, h);
    if g == 0 {
        return format!("{w}:{h}");
    }
    format!("{}:{}", w / g, h / g)
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calculate_target_dimensions_16_9() {
        assert_eq!(calculate_target_dimensions(1280, 720, 1080), Ok((1920, 1080)));
        assert_eq!(calculate_target_dimensions(1280, 720, 1440), Ok((2560, 1440)));
        assert_eq!(calculate_target_dimensions(1920, 1080, 2160), Ok((3840, 2160)));
    }

    #[test]
    fn test_calculate_target_dimensions_even_rounding() {
        // 853x480 -> 1080p: 853 * (1080/480) = 1919.25 -> 1919 -> rounded to even 1920
        assert_eq!(calculate_target_dimensions(853, 480, 1080), Ok((1920, 1080)));
        // 1001x720 -> 1080p: 1001 * 1.5 = 1501.5 -> 1502 (even)
        assert_eq!(calculate_target_dimensions(1001, 720, 1080), Ok((1502, 1080)));
    }

    #[test]
    fn test_calculate_target_dimensions_rejects_downscale_or_equal() {
        assert!(calculate_target_dimensions(1920, 1080, 1080).is_err());
        assert!(calculate_target_dimensions(3840, 2160, 1440).is_err());
        assert!(calculate_target_dimensions(0, 720, 1080).is_err());
    }

    #[test]
    fn test_parse_ffprobe_json_hdr10_and_subs() {
        let json = r#"{
            "streams": [
                {
                    "codec_type": "video",
                    "codec_name": "hevc",
                    "width": 1920,
                    "height": 1080,
                    "display_aspect_ratio": "16:9",
                    "avg_frame_rate": "24000/1001",
                    "r_frame_rate": "24000/1001",
                    "pix_fmt": "yuv420p10le",
                    "color_space": "bt2020nc",
                    "color_primaries": "bt2020",
                    "color_transfer": "smpte2084",
                    "field_order": "progressive"
                },
                { "codec_type": "audio", "codec_name": "aac" },
                { "codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle" }
            ],
            "format": {
                "duration": "120.5",
                "size": "1048576"
            }
        }"#;

        let info = parse_ffprobe_json(json, "/tmp/sample movie.mkv").unwrap();
        assert_eq!(info.file_name, "sample movie.mkv");
        assert_eq!(info.width, 1920);
        assert_eq!(info.height, 1080);
        assert_eq!(info.bit_depth, 10);
        assert!(info.is_hdr10);
        assert!(!info.is_dolby_vision);
        assert!(!info.is_interlaced);
        assert_eq!(info.audio_streams, 1);
        assert_eq!(info.subtitle_streams, 1);
        assert!(!info.mp4_compatible);
        assert!((info.fps - 23.976).abs() < 0.01);
        assert_eq!(info.duration_sec, 120.5);
        assert_eq!(info.file_size_bytes, 1048576);
    }

    #[test]
    fn test_parse_ffprobe_json_dolby_vision_interlaced() {
        let json = r#"{
            "streams": [
                {
                    "codec_type": "video",
                    "codec_name": "hevc",
                    "codec_tag_string": "dvhe",
                    "width": 1280,
                    "height": 720,
                    "r_frame_rate": "30/1",
                    "pix_fmt": "yuv420p",
                    "field_order": "tt"
                },
                { "codec_type": "subtitle", "codec_name": "mov_text" }
            ],
            "format": { "duration": "60.0", "size": "5000" }
        }"#;

        let info = parse_ffprobe_json(json, "clip.mp4").unwrap();
        assert_eq!(info.bit_depth, 8);
        assert!(info.is_dolby_vision);
        assert!(info.is_interlaced);
        assert!(info.mp4_compatible);
        assert_eq!(info.display_aspect_ratio, "16:9");
    }
}
