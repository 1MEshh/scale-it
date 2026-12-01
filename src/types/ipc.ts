export type TargetResolution = "1080p" | "2k" | "4k";
export type UpscalePreset = "cinema" | "anime" | "gaming" | "fast" | "deep_ai";
export type QualityTier = "balanced" | "high" | "near_lossless";
export type OutputContainer = "mkv" | "mp4";

export interface GpuDevice {
  id: number;
  name: string;
  vendor: "nvidia" | "amd" | "intel" | "software";
  discrete: boolean;
}

export interface SystemCapabilities {
  ffmpegPath: string;
  ffprobePath: string;
  hasLibplacebo: boolean;
  hasRealesrgan: boolean;
  realesrganPath: string | null;
  gpus: GpuDevice[];
  selectedGpuId: number;
  supportedEncoders: string[];
  selectedTier: 1 | 2 | 3;
}

export interface MediaInfo {
  path: string;
  fileName: string;
  width: number;
  height: number;
  displayAspectRatio: string;
  fps: number;
  durationSec: number;
  fileSizeBytes: number;
  codec: string;
  pixFmt: string;
  bitDepth: 8 | 10;
  colorSpace: string;
  colorPrimaries: string;
  colorTransfer: string;
  isHdr10: boolean;
  isDolbyVision: boolean;
  isInterlaced: boolean;
  audioStreams: number;
  subtitleStreams: number;
  mp4Compatible: boolean;
}

export interface UpscaleRequest {
  id: string;
  inputPath: string;
  outputPath: string;
  target: TargetResolution;
  preset: UpscalePreset;
  quality: QualityTier;
  container: OutputContainer;
  encoder: string;
  gpuId: number;
}

export interface PreviewResult {
  originalPath: string;
  upscaledPath: string;
  renderMs: number;
}

export interface JobProgressEvent {
  id: string;
  percent: number;
  fps: number;
  etaSec: number | null;
  status: "queued" | "running" | "done" | "cancelled" | "error";
  outputPath?: string;
  error?: string;
}

export interface StartStreamRequest {
  inputPath: string;
  target: TargetResolution;
  preset: UpscalePreset;
  encoder: string;
  gpuId: number;
  startSec: number;
  bufferTargetSec: number;
}

export interface WatchSessionInfo {
  sessionId: string;
  playlistUrl: string;
  subtitlesUrl: string | null;
  durationSec: number;
  targetWidth: number;
  targetHeight: number;
}

export interface StreamBufferEvent {
  sessionId: string;
  bufferedUntilSec: number;
  bufferedAheadSec: number;
  fps: number;
  state: "buffering" | "throttled" | "ready" | "eof" | "stopped" | "error";
  error?: string;
}
