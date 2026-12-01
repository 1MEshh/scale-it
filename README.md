# Scale It

![Scale It preview](docs/screenshot.png)

A simple desktop app for upscaling videos on Windows and Linux. Drop a video to watch it live in upscaled 4K right away, or inspect the before-and-after preview up to 400% zoom, pick an output folder, and export at `1080p`, `2K`, or `4K`.

Original color space, HDR10 metadata, audio tracks, subtitles, and chapters are kept untouched.

## Watch Live

Drag and drop any video and switch to **Watch Live** to play it in upscaled 4K immediately, with no export required.

Scale It upscales video on the fly into a YouTube-style 5–10 minute rolling ahead buffer served over a local loopback HLS stream (`127.0.0.1`), so playback stays smooth without writing a full output file to disk.

## Download & Install

### Windows (Portable)
1. Download `Scale-It_<version>_win64_portable.zip` from [Releases](../../releases).
2. Extract the zip file anywhere.
3. Open `scale-it.exe`.

Nothing is installed on your computer. FFmpeg, `libplacebo`, `realesrgan-ncnn-vulkan`, AI models, and shaders are already inside the folder.

### Linux (Arch / Wayland / X11)
Run this in your terminal:

```bash
curl -fsSL https://raw.githubusercontent.com/1MEshh/scale-it/main/scripts/install.sh | bash
```

- **Arch Linux**: installs the native package using `pacman` (`ffmpeg`, `libplacebo`, `vulkan-icd-loader`, and bundled AI models).
- **Other Linux distros**: installs the self-contained AppImage to `~/.local/bin/scale-it`.

## Modes

| Mode | What it uses | Best for |
| :--- | :--- | :--- |
| `Cinema 4K` | `libplacebo` (`ArtCNN_C4F16` + `CAS_Sharp`) | Movies, TV shows, general 4K upscaling (default) |
| `Anime 4K` | `libplacebo` (`Anime4K` + `CAS_Sharp`) | Anime and 2D animation |
| `Gaming 4K` | `libplacebo` (`FSRCNNX` + `CAS_Sharp`) | Gameplay and sharp UI or text |
| `Express 4K` | `libplacebo` (`ewa_lanczossharp` + `CAS_Sharp`) | Fastest GPU shader upscaling for long videos and Watch Live |
| `Deep AI (Slow)` | `realesrgan-ncnn-vulkan` | Short clips where you want heavy per-frame AI reconstruction |

On an NVIDIA RTX 3060, the four GPU shader modes export a 30-minute video to 4K in roughly 5.5–7 minutes. `Deep AI (Slow)` runs frame-by-frame Real-ESRGAN inference and is meant for short clips.

## Hardware Support

Scale It detects your GPU and hardware encoder automatically (NVIDIA `NVENC`, AMD `AMF` / `VAAPI`, Intel `QSV` / `VAAPI`, or CPU fallback `libx265` / `libx264`).

## Build from Source

Requires Node.js 22+, Rust stable, `ffmpeg` (with `--enable-libplacebo` and `--enable-vulkan`), and `webkit2gtk-4.1` on Linux.

```bash
npm ci
npm run tauri build
```

## License

MIT. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
