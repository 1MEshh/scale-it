import type { TargetResolution } from "../types/ipc";

export const TARGET_HEIGHTS: Record<TargetResolution, number> = {
  "1080p": 1080,
  "2k": 1440,
  "4k": 2160,
};

export const TARGET_LABELS: Record<TargetResolution, string> = {
  "1080p": "1080p",
  "2k": "2K",
  "4k": "4K",
};

/** Format seconds as MM:SS.d or HH:MM:SS.d for tabular-nums display. */
export function formatTimestamp(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "00:00.0";
  const hrs = Math.floor(seconds / 3600);
  const mins = Math.floor((seconds % 3600) / 60);
  const secs = seconds % 60;
  const secStr = secs.toFixed(1).padStart(4, "0");
  if (hrs > 0) {
    return `${hrs}:${String(mins).padStart(2, "0")}:${secStr}`;
  }
  return `${String(mins).padStart(2, "0")}:${secStr}`;
}

/** Format playback seconds as MM:SS or H:MM:SS for player time readouts. */
export function formatPlaybackClock(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "00:00";
  const whole = Math.floor(seconds);
  const hrs = Math.floor(whole / 3600);
  const mins = Math.floor((whole % 3600) / 60);
  const secs = whole % 60;
  if (hrs > 0) {
    return `${hrs}:${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
  }
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}

/** Format buffered-ahead duration as +Xm YYs for the live stream HUD. */
export function formatBufferAhead(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return "+0m 00s";
  const whole = Math.floor(seconds);
  const mins = Math.floor(whole / 60);
  const secs = whole % 60;
  return `+${mins}m ${String(secs).padStart(2, "0")}s`;
}

/** Format ETA seconds as compact human-readable duration (e.g. 1m 24s). */
export function formatEta(etaSec: number | null): string {
  if (etaSec === null || !Number.isFinite(etaSec) || etaSec < 0) return "--";
  const rounded = Math.ceil(etaSec);
  if (rounded < 60) return `${rounded}s`;
  const mins = Math.floor(rounded / 60);
  const secs = rounded % 60;
  if (mins < 60) return `${mins}m ${String(secs).padStart(2, "0")}s`;
  const hrs = Math.floor(mins / 60);
  return `${hrs}h ${mins % 60}m`;
}

/** Format byte count into compact binary-ish storage units. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const idx = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const value = bytes / Math.pow(1024, idx);
  return `${value >= 100 ? value.toFixed(0) : value.toFixed(1)} ${units[idx]}`;
}

/** Normalize color space label for compact telemetry display. */
export function formatColorSpace(colorSpace: string, primaries: string): string {
  const raw = (primaries || colorSpace || "bt709").toLowerCase();
  if (raw.includes("2020")) return "BT.2020";
  if (raw.includes("709")) return "BT.709";
  if (raw.includes("601")) return "BT.601";
  return raw.toUpperCase();
}
