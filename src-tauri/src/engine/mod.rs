pub mod ai_pipeline;
pub mod hardware;
pub mod pipeline;
pub mod preview;
pub mod sidecar;
pub mod stream;

use tokio::process::Command;

/// Suppress console window creation on Windows when spawning CLI sidecars (`ffmpeg`, `ffprobe`, `realesrgan`).
pub fn configure_background_command(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
