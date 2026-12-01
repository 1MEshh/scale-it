use std::path::{Path, PathBuf};

use tokio::process::Command;

use crate::engine::configure_background_command;

#[derive(Debug, Clone)]
pub struct SidecarPaths {
    pub ffmpeg: String,
    pub ffprobe: String,
    pub has_libplacebo: bool,
    pub realesrgan: Option<String>,
    pub realesrgan_models: Option<PathBuf>,
}

/// Resolve `ffmpeg`, `ffprobe`, and optional `realesrgan-ncnn-vulkan` binaries
/// (bundled sidecar first, then system/data paths) and check `libplacebo` support.
pub async fn resolve_sidecars(resource_dir: Option<&Path>) -> Result<SidecarPaths, String> {
    let ffmpeg = resolve_binary("ffmpeg", resource_dir).await?;
    let ffprobe = resolve_binary("ffprobe", resource_dir).await?;
    let (has_libplacebo, (realesrgan, realesrgan_models)) = tokio::join!(
        check_libplacebo_support(&ffmpeg),
        resolve_realesrgan(resource_dir)
    );

    Ok(SidecarPaths {
        ffmpeg,
        ffprobe,
        has_libplacebo,
        realesrgan,
        realesrgan_models,
    })
}

/// Search for `realesrgan-ncnn-vulkan` and its `models/` directory containing `.param` files.
pub async fn resolve_realesrgan(resource_dir: Option<&Path>) -> (Option<String>, Option<PathBuf>) {
    let exe_name = if cfg!(windows) {
        "realesrgan-ncnn-vulkan.exe"
    } else {
        "realesrgan-ncnn-vulkan"
    };

    let search_dirs = build_ai_search_dirs(resource_dir);

    let mut found_bin: Option<PathBuf> = None;
    let mut found_models: Option<PathBuf> = None;

    for dir in &search_dirs {
        let bin_candidate = dir.join(exe_name);
        if found_bin.is_none() && verify_realesrgan_binary(&bin_candidate).await {
            found_bin = Some(bin_candidate);
            let colocated_models = dir.join("models");
            if is_valid_models_dir(&colocated_models) {
                found_models = Some(colocated_models);
                break;
            }
        }
    }

    if found_models.is_none() {
        for dir in &search_dirs {
            let models_candidate = dir.join("models");
            if is_valid_models_dir(&models_candidate) {
                found_models = Some(models_candidate);
                break;
            }
        }
    }

    (
        found_bin.map(|p| p.to_string_lossy().to_string()),
        found_models,
    )
}

fn build_ai_search_dirs(resource_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(exe_dir) = current_exe.parent() {
            dirs.push(exe_dir.to_path_buf());
            dirs.push(exe_dir.join("ai"));
        }
    }

    if let Some(res) = resource_dir {
        dirs.push(res.to_path_buf());
        dirs.push(res.join("ai"));
        dirs.push(res.join("resources").join("ai"));
    }

    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            dirs.push(PathBuf::from(xdg_data).join("scale-it").join("ai"));
        }
    }

    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            dirs.push(
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("scale-it")
                    .join("ai"),
            );
        }
    }

    dirs.push(PathBuf::from("/usr/share/scale-it/ai"));

    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join("src-tauri").join("resources").join("ai"));
        dirs.push(cwd.join("resources").join("ai"));
    }

    dirs
}

async fn verify_realesrgan_binary(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = tokio::fs::metadata(path).await {
            if meta.permissions().mode() & 0o111 == 0 {
                return false;
            }
        } else {
            return false;
        }
    }

    let mut cmd = Command::new(path);
    cmd.arg("-h");
    match configure_background_command(&mut cmd).output().await {
        Ok(out) => {
            if out.status.success() {
                return true;
            }
            // realesrgan-ncnn-vulkan often exits non-zero (e.g. 255) on `-h` after printing usage.
            let combined = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let lower = combined.to_ascii_lowercase();
            lower.contains("usage") || lower.contains("realesrgan") || lower.contains("-i ")
        }
        Err(_) => false,
    }
}

fn is_valid_models_dir(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let p = entry.path();
        p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("param"))
                .unwrap_or(false)
    })
}

async fn resolve_binary(name: &str, resource_dir: Option<&Path>) -> Result<String, String> {
    let exe_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };

    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(exe_dir) = current_exe.parent() {
            candidates.push(exe_dir.join(&exe_name));
            candidates.push(exe_dir.join("binaries").join(&exe_name));
        }
    }

    if let Some(res) = resource_dir {
        candidates.push(res.join(&exe_name));
        candidates.push(res.join("bin").join(&exe_name));
        candidates.push(res.join("binaries").join(&exe_name));
    }

    for candidate in candidates {
        if candidate.is_file() {
            let candidate_str = candidate.to_string_lossy().to_string();
            if verify_binary_runs(&candidate_str).await {
                return Ok(candidate_str);
            }
        }
    }

    // Fallback to system PATH
    if verify_binary_runs(name).await {
        return Ok(name.to_string());
    }

    Err(format!(
        "Could not locate a working '{name}' binary in bundled resources or system PATH"
    ))
}

async fn verify_binary_runs(bin: &str) -> bool {
    let mut cmd = Command::new(bin);
    cmd.arg("-version");
    configure_background_command(&mut cmd)
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

async fn check_libplacebo_support(ffmpeg_path: &str) -> bool {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-filters"]);
    let output = configure_background_command(&mut cmd).output().await;

    match output {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            stdout.lines().any(|line| line.contains("libplacebo"))
        }
        _ => false,
    }
}

/// Locate a shader file by filename across bundled resources, portable executable
/// directories, XDG user/system data directories, or development workspace.
pub fn resolve_shader_path(
    shader_filename: &str,
    resource_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    if shader_filename.is_empty()
        || shader_filename.contains('/')
        || shader_filename.contains('\\')
        || shader_filename.contains("..")
    {
        return Err(format!("Invalid shader filename: {shader_filename}"));
    }

    let mut candidates = Vec::new();

    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(exe_dir) = current_exe.parent() {
            candidates.push(exe_dir.join("resources").join("shaders").join(shader_filename));
            candidates.push(exe_dir.join("shaders").join(shader_filename));
        }
    }

    if let Some(res) = resource_dir {
        candidates.push(res.join("resources").join("shaders").join(shader_filename));
        candidates.push(res.join("shaders").join(shader_filename));
        candidates.push(res.join(shader_filename));
    }

    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            candidates.push(
                PathBuf::from(xdg_data)
                    .join("scale-it")
                    .join("shaders")
                    .join(shader_filename),
            );
        }
    }

    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            candidates.push(
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("scale-it")
                    .join("shaders")
                    .join(shader_filename),
            );
        }
    }

    candidates.push(
        PathBuf::from("/usr/share/scale-it/shaders").join(shader_filename),
    );

    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(
            cwd.join("src-tauri")
                .join("resources")
                .join("shaders")
                .join(shader_filename),
        );
        candidates.push(cwd.join("resources").join("shaders").join(shader_filename));
    }

    for path in candidates {
        if path.is_file() {
            return Ok(path);
        }
    }

    Err(format!("Shader file not found: {shader_filename}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn test_is_valid_models_dir() {
        let base = std::env::temp_dir().join(format!("scale-it-test-{}", Uuid::new_v4()));
        let empty_models = base.join("empty");
        let valid_models = base.join("valid");
        std::fs::create_dir_all(&empty_models).unwrap();
        std::fs::create_dir_all(&valid_models).unwrap();
        std::fs::write(empty_models.join("readme.txt"), "no models").unwrap();
        std::fs::write(valid_models.join("realesr-animevideov3-x2.param"), "7767517").unwrap();

        assert!(!is_valid_models_dir(&base.join("missing")));
        assert!(!is_valid_models_dir(&empty_models));
        assert!(is_valid_models_dir(&valid_models));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_resolve_realesrgan_from_resource_ai_dir() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!("scale-it-res-{}", Uuid::new_v4()));
        let ai_dir = base.join("resources").join("ai");
        let models_dir = ai_dir.join("models");
        std::fs::create_dir_all(&models_dir).unwrap();
        std::fs::write(models_dir.join("realesrgan-x4plus.param"), "param").unwrap();

        let bin_path = ai_dir.join("realesrgan-ncnn-vulkan");
        std::fs::write(&bin_path, "#!/bin/sh\necho 'Usage: realesrgan-ncnn-vulkan'\nexit 255\n")
            .unwrap();
        let mut perms = std::fs::metadata(&bin_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&bin_path, perms).unwrap();

        let (bin, models) = resolve_realesrgan(Some(&base)).await;
        assert_eq!(bin.as_deref(), Some(bin_path.to_string_lossy().as_ref()));
        assert_eq!(models.as_deref(), Some(models_dir.as_path()));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_resolve_shader_path_from_resource_dir_and_rejects_traversal() {
        let base = std::env::temp_dir().join(format!("scale-it-shader-{}", Uuid::new_v4()));
        let shaders_dir = base.join("resources").join("shaders");
        std::fs::create_dir_all(&shaders_dir).unwrap();
        let cas = shaders_dir.join("CAS_Sharp.glsl");
        std::fs::write(&cas, "//!HOOK OUTPUT\n").unwrap();

        let resolved = resolve_shader_path("CAS_Sharp.glsl", Some(&base)).unwrap();
        assert_eq!(resolved, cas);
        assert!(resolve_shader_path("../evil.glsl", Some(&base)).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
