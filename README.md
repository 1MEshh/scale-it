# Scale It

![Scale It preview](docs/screenshot.png)

A simple desktop app for upscaling videos on Windows and Linux. Drop a video, inspect the before-and-after preview up to 400% zoom, pick an output folder, and export at `1080p`, `2K`, or `4K`.

Original color space, HDR10 metadata, audio tracks, subtitles, and chapters are kept untouched.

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
| `AI Studio` | `realesr-animevideov3` + `cas` | Movies, TV shows, general 4K upscaling (default) |
| `AI Anime` | `realesr-animevideov3` (2x/3x/4x) | Anime and 2D animation |
| `AI Max Detail` | `realesrgan-x4plus` (4x) | Short clips where you want maximum detail |
| `Fast Shader` | `libplacebo` (`ArtCNN` + `cas`) | Fast upscaling for long movies |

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
