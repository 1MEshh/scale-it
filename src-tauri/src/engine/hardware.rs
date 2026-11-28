use tokio::process::Command;
use tokio::task::JoinSet;

use crate::engine::configure_background_command;
use crate::types::GpuDevice;

const CANDIDATE_ENCODERS: &[&str] = &[
    "hevc_nvenc",
    "h264_nvenc",
    "av1_nvenc",
    "hevc_amf",
    "h264_amf",
    "av1_amf",
    "hevc_qsv",
    "h264_qsv",
    "av1_qsv",
    "hevc_vaapi",
    "h264_vaapi",
    "av1_vaapi",
    "libx265",
    "libx264",
];

/// Enumerate available GPUs, placing discrete GPUs first.
pub async fn enumerate_gpus() -> Vec<GpuDevice> {
    let mut vk_cmd = Command::new("vulkaninfo");
    vk_cmd.arg("--summary");
    if let Ok(output) = configure_background_command(&mut vk_cmd).output().await {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let parsed = parse_vulkaninfo_summary(&stdout);
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }

    let mut nv_cmd = Command::new("nvidia-smi");
    nv_cmd.args(["--query-gpu=index,name", "--format=csv,noheader"]);
    if let Ok(output) = configure_background_command(&mut nv_cmd).output().await {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let mut gpus = Vec::new();
            for line in stdout.lines() {
                if let Some((idx_s, name)) = line.split_once(',') {
                    if let Ok(id) = idx_s.trim().parse::<u32>() {
                        gpus.push(GpuDevice {
                            id,
                            name: name.trim().to_string(),
                            vendor: "NVIDIA".to_string(),
                            discrete: true,
                        });
                    }
                }
            }
            if !gpus.is_empty() {
                return gpus;
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let win_gpus = enumerate_windows_gpus().await;
        if !win_gpus.is_empty() {
            return win_gpus;
        }
    }

    #[cfg(target_os = "linux")]
    {
        let sysfs_gpus = enumerate_linux_sysfs_gpus().await;
        if !sysfs_gpus.is_empty() {
            return sysfs_gpus;
        }
    }

    vec![GpuDevice {
        id: 0,
        name: "Default Graphics Adapter".to_string(),
        vendor: "Unknown".to_string(),
        discrete: true,
    }]
}

/// Parse `vulkaninfo --summary` output into `GpuDevice` list, sorted discrete-first.
pub fn parse_vulkaninfo_summary(summary: &str) -> Vec<GpuDevice> {
    let mut devices = Vec::new();
    let mut current_id: Option<u32> = None;
    let mut name = String::new();
    let mut vendor_id = String::new();
    let mut device_type = String::new();

    let flush = |id: Option<u32>,
                 name: &mut String,
                 vendor_id: &mut String,
                 device_type: &mut String,
                 out: &mut Vec<GpuDevice>| {
        if let Some(gpu_id) = id {
            if !name.is_empty() && !device_type.contains("PHYSICAL_DEVICE_TYPE_CPU") {
                let discrete = device_type.contains("DISCRETE_GPU");
                let vendor = vendor_from_pci_id(vendor_id, name);
                out.push(GpuDevice {
                    id: gpu_id,
                    name: name.clone(),
                    vendor,
                    discrete,
                });
            }
        }
        name.clear();
        vendor_id.clear();
        device_type.clear();
    };

    for raw_line in summary.lines() {
        let line = raw_line.trim();
        if line.starts_with("GPU") && line.ends_with(':') {
            flush(
                current_id,
                &mut name,
                &mut vendor_id,
                &mut device_type,
                &mut devices,
            );
            let num_part = line.trim_start_matches("GPU").trim_end_matches(':');
            current_id = num_part.parse::<u32>().ok();
        } else if current_id.is_some() {
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                match key {
                    "deviceName" => name = val.to_string(),
                    "vendorID" => vendor_id = val.to_string(),
                    "deviceType" => device_type = val.to_string(),
                    _ => {}
                }
            }
        }
    }

    flush(
        current_id,
        &mut name,
        &mut vendor_id,
        &mut device_type,
        &mut devices,
    );

    devices.sort_by(|a, b| b.discrete.cmp(&a.discrete).then_with(|| a.id.cmp(&b.id)));
    devices
}

fn vendor_from_pci_id(vendor_id: &str, name: &str) -> String {
    let lower_id = vendor_id.to_ascii_lowercase();
    if lower_id == "0x10de" {
        "NVIDIA".to_string()
    } else if lower_id == "0x1002" {
        "AMD".to_string()
    } else if lower_id == "0x8086" {
        "Intel".to_string()
    } else if lower_id == "0x106b" {
        "Apple".to_string()
    } else {
        let upper = name.to_ascii_uppercase();
        if upper.contains("NVIDIA") {
            "NVIDIA".to_string()
        } else if upper.contains("AMD") || upper.contains("RADEON") {
            "AMD".to_string()
        } else if upper.contains("INTEL") {
            "Intel".to_string()
        } else {
            "Unknown".to_string()
        }
    }
}

#[cfg(target_os = "windows")]
async fn enumerate_windows_gpus() -> Vec<GpuDevice> {
    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "(Get-CimInstance Win32_VideoController | Select-Object -ExpandProperty Name)",
    ]);
    let Ok(output) = configure_background_command(&mut cmd).output().await else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut gpus = Vec::new();
    for (idx, line) in stdout.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let vendor = vendor_from_pci_id("", trimmed);
        let discrete = vendor == "NVIDIA" || vendor == "AMD";
        gpus.push(GpuDevice {
            id: idx as u32,
            name: trimmed.to_string(),
            vendor,
            discrete,
        });
    }
    gpus.sort_by(|a, b| b.discrete.cmp(&a.discrete).then_with(|| a.id.cmp(&b.id)));
    gpus
}

#[cfg(target_os = "linux")]
async fn enumerate_linux_sysfs_gpus() -> Vec<GpuDevice> {
    let mut gpus = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir("/sys/class/drm").await else {
        return gpus;
    };

    let mut idx = 0u32;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let fname = entry.file_name();
        let name_str = fname.to_string_lossy();
        if !name_str.starts_with("card") || name_str.contains('-') {
            continue;
        }
        let vendor_path = entry.path().join("device").join("vendor");
        if let Ok(vendor_hex) = tokio::fs::read_to_string(&vendor_path).await {
            let trimmed = vendor_hex.trim();
            let vendor = vendor_from_pci_id(trimmed, "");
            let discrete = vendor == "NVIDIA" || vendor == "AMD";
            gpus.push(GpuDevice {
                id: idx,
                name: format!("{vendor} GPU ({name_str})"),
                vendor,
                discrete,
            });
            idx += 1;
        }
    }

    gpus.sort_by(|a, b| b.discrete.cmp(&a.discrete).then_with(|| a.id.cmp(&b.id)));
    gpus
}

/// Probe candidate encoders with a 1-frame synthetic encode and return only those that exit 0.
pub async fn probe_encoders(ffmpeg_path: &str) -> Vec<String> {
    let mut set = JoinSet::new();

    for (idx, &enc) in CANDIDATE_ENCODERS.iter().enumerate() {
        let bin = ffmpeg_path.to_string();
        let encoder = enc.to_string();
        set.spawn(async move {
            let mut args = vec![
                "-hide_banner".to_string(),
                "-loglevel".to_string(),
                "error".to_string(),
            ];
            if encoder.ends_with("_vaapi") {
                args.push("-vaapi_device".to_string());
                args.push("/dev/dri/renderD128".to_string());
            }
            args.extend([
                "-f".to_string(),
                "lavfi".to_string(),
                "-i".to_string(),
                "color=c=black:s=256x256:d=0.05".to_string(),
                "-frames:v".to_string(),
                "1".to_string(),
            ]);
            if encoder.ends_with("_vaapi") {
                args.push("-vf".to_string());
                args.push("format=nv12,hwupload".to_string());
            }
            args.extend([
                "-c:v".to_string(),
                encoder.clone(),
                "-f".to_string(),
                "null".to_string(),
                "-".to_string(),
            ]);

            let mut cmd = Command::new(&bin);
            cmd.args(&args);
            let ok = configure_background_command(&mut cmd)
                .output()
                .await
                .map(|o| o.status.success())
                .unwrap_or(false);
            (idx, encoder, ok)
        });
    }

    let mut results: Vec<(usize, String)> = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok((idx, enc, true)) = res {
            results.push((idx, enc));
        }
    }

    results.sort_by_key(|(idx, _)| *idx);
    results.into_iter().map(|(_, enc)| enc).collect()
}

/// Determine best working pipeline tier:
/// - Tier 1: `libplacebo` + hardware encoder
/// - Tier 2: `libplacebo` + software encoder (`libx265` / `libx264`)
/// - Tier 3: CPU `scale` fallback
pub async fn detect_best_tier(
    ffmpeg_path: &str,
    has_libplacebo: bool,
    supported_encoders: &[String],
) -> u8 {
    if !has_libplacebo {
        return 3;
    }

    let hw_enc = supported_encoders.iter().find(|e| is_hardware_encoder(e));
    if let Some(enc) = hw_enc {
        if test_libplacebo_pipeline(ffmpeg_path, enc, "nv12").await {
            return 1;
        }
    }

    let sw_enc = supported_encoders
        .iter()
        .find(|e| e.as_str() == "libx265" || e.as_str() == "libx264");
    if let Some(enc) = sw_enc {
        if test_libplacebo_pipeline(ffmpeg_path, enc, "yuv420p").await {
            return 2;
        }
    }

    3
}

pub fn is_hardware_encoder(encoder: &str) -> bool {
    encoder.ends_with("_nvenc")
        || encoder.ends_with("_vaapi")
        || encoder.ends_with("_amf")
        || encoder.ends_with("_qsv")
}

async fn test_libplacebo_pipeline(ffmpeg_path: &str, encoder: &str, pix_fmt: &str) -> bool {
    let mut vf = format!("libplacebo=w=512:h=512:upscaler=ewa_lanczossharp,format={pix_fmt}");
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
    ];
    if encoder.ends_with("_vaapi") {
        args.push("-vaapi_device".to_string());
        args.push("/dev/dri/renderD128".to_string());
        vf.push_str(",hwupload");
    }
    args.extend([
        "-f".to_string(),
        "lavfi".to_string(),
        "-i".to_string(),
        "color=c=black:s=256x256:d=0.1".to_string(),
        "-frames:v".to_string(),
        "2".to_string(),
        "-vf".to_string(),
        vf,
        "-c:v".to_string(),
        encoder.to_string(),
        "-f".to_string(),
        "null".to_string(),
        "-".to_string(),
    ]);
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(&args);
    configure_background_command(&mut cmd)
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_vulkaninfo_summary_orders_discrete_first() {
        let sample = r#"
Devices:
========
GPU0:
	vendorID           = 0x8086
	deviceType         = PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU
	deviceName         = Intel(R) UHD Graphics 730
GPU1:
	vendorID           = 0x10de
	deviceType         = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU
	deviceName         = NVIDIA GeForce RTX 3060
GPU2:
	vendorID           = 0x10005
	deviceType         = PHYSICAL_DEVICE_TYPE_CPU
	deviceName         = llvmpipe
"#;
        let gpus = parse_vulkaninfo_summary(sample);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].id, 1);
        assert_eq!(gpus[0].vendor, "NVIDIA");
        assert!(gpus[0].discrete);
        assert_eq!(gpus[1].id, 0);
        assert_eq!(gpus[1].vendor, "Intel");
        assert!(!gpus[1].discrete);
    }
}
