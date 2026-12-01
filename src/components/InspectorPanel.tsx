import { useState } from "react";
import { AlertTriangle, ChevronDown, ChevronRight, FolderOpen, Play, Square } from "lucide-react";
import type { QueueItem, QueueItemPatch } from "../hooks/useUpscaler";
import type {
  OutputContainer,
  QualityTier,
  SystemCapabilities,
  TargetResolution,
  UpscalePreset,
} from "../types/ipc";
import {
  formatBytes,
  formatColorSpace,
  TARGET_HEIGHTS,
  TARGET_LABELS,
} from "../utils/format";

interface InspectorPanelProps {
  item: QueueItem;
  queue: QueueItem[];
  capabilities: SystemCapabilities | null;
  statusMessage: string;
  outputFolder?: string | null;
  onChooseOutputFolder?: () => void;
  onRevealOutput?: (path: string) => void;
  onUpdate: (id: string, patch: QueueItemPatch) => void;
  onStartAll: () => void;
  onCancel: (id: string) => void;
}

const TARGET_OPTIONS: TargetResolution[] = ["1080p", "2k", "4k"];

const PRESET_OPTIONS: Array<{
  id: UpscalePreset;
  label: string;
  description: string;
}> = [
  {
    id: "cinema",
    label: "Cinema 4K",
    description: "ArtCNN neural shader + GPU CAS",
  },
  {
    id: "anime",
    label: "Anime 4K",
    description: "Anime4K CNN shader + GPU CAS",
  },
  {
    id: "gaming",
    label: "Gaming 4K",
    description: "FSRCNNX crisp shader + GPU CAS",
  },
  {
    id: "fast",
    label: "Express 4K",
    description: "EWA Lanczos Sharp + GPU CAS (fastest)",
  },
  {
    id: "deep_ai",
    label: "Deep AI (Slow)",
    description: "Real-ESRGAN 4x · short clips only",
  },
];

const QUALITY_OPTIONS: Array<{ id: QualityTier; label: string }> = [
  { id: "balanced", label: "Balanced" },
  { id: "high", label: "High" },
  { id: "near_lossless", label: "Near Lossless" },
];

export function InspectorPanel({
  item,
  queue,
  capabilities,
  statusMessage,
  outputFolder = null,
  onChooseOutputFolder,
  onRevealOutput,
  onUpdate,
  onStartAll,
  onCancel,
}: InspectorPanelProps) {
  const [advancedOpen, setAdvancedOpen] = useState<boolean>(false);

  const { media } = item;
  const targetHeight = TARGET_HEIGHTS[item.target];
  const isTargetBelowOrEqual = targetHeight <= media.height;
  const isRunning = item.progress.status === "running";
  const runnableCount = queue.filter(
    (q) =>
      q.progress.status === "queued" ||
      q.progress.status === "cancelled" ||
      q.progress.status === "error",
  ).length;
  const anyRunning = queue.some((q) => q.progress.status === "running");

  const warnings: string[] = [];
  if (media.isDolbyVision) {
    warnings.push("Dolby Vision detected — base layer only.");
  }
  if (media.isInterlaced) {
    warnings.push("Interlaced source — deinterlace filter active.");
  }
  if (isTargetBelowOrEqual) {
    warnings.push(`Target (${targetHeight}p) is not above source height (${media.height}p).`);
  }

  const encoders = capabilities?.supportedEncoders ?? [item.encoder];
  const gpus = capabilities?.gpus ?? [];
  const colorLabel = formatColorSpace(media.colorSpace, media.colorPrimaries);

  return (
    <aside
      aria-label="Upscale settings inspector"
      className="flex w-[320px] shrink-0 flex-col border-l border-[#23272F] bg-[#121417]"
    >
      <div className="flex-1 overflow-y-auto p-4 space-y-5">
        {/* Source Telemetry */}
        <section aria-label="Source telemetry" className="space-y-2">
          <div className="flex items-center justify-between">
            <h2 className="text-[11px] font-medium tracking-wider text-[#A0A7B4] uppercase">
              Source
            </h2>
            <span className="font-mono text-[11px] tabular-nums text-[#737B8A]">
              {media.codec.toUpperCase()} · {formatBytes(media.fileSizeBytes)}
            </span>
          </div>
          <div className="rounded border border-[#23272F] bg-[#0B0C0E] px-2.5 py-2 font-mono text-xs tabular-nums text-[#F5F6F8]">
            {media.width}×{media.height} · {media.fps.toFixed(2)} fps · {colorLabel} ·{" "}
            {media.bitDepth}-bit
          </div>
        </section>

        {/* Warnings */}
        {warnings.length > 0 && (
          <div
            role="note"
            aria-label="Source warnings"
            className="space-y-1.5 rounded border border-[#E5A032]/40 bg-[#0B0C0E] px-2.5 py-2"
          >
            {warnings.map((msg) => (
              <p key={msg} className="flex items-start gap-2 text-xs text-[#E5A032]">
                <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                <span>{msg}</span>
              </p>
            ))}
          </div>
        )}

        {/* Target Resolution */}
        <section aria-label="Target resolution" className="space-y-2">
          <h2 className="text-[11px] font-medium tracking-wider text-[#A0A7B4] uppercase">
            Target Resolution
          </h2>
          <div
            role="radiogroup"
            aria-label="Target resolution"
            className="grid grid-cols-3 gap-1 rounded border border-[#23272F] bg-[#0B0C0E] p-1"
          >
            {TARGET_OPTIONS.map((res) => {
              const disabled = TARGET_HEIGHTS[res] <= media.height || isRunning;
              const selected = item.target === res;
              return (
                <button
                  key={res}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  disabled={disabled}
                  onClick={() => onUpdate(item.id, { target: res })}
                  className={`rounded-xs py-1.5 font-mono text-xs font-medium tabular-nums transition-colors ${
                    selected
                      ? "bg-[#E5A032] text-[#0B0C0E]"
                      : disabled
                        ? "cursor-not-allowed text-[#737B8A]/50"
                        : "text-[#A0A7B4] hover:bg-[#191C21] hover:text-[#F5F6F8]"
                  }`}
                >
                  {TARGET_LABELS[res]}
                </button>
              );
            })}
          </div>
        </section>

        {/* Preset Selector */}
        <section aria-label="Upscale preset" className="space-y-2">
          <h2 className="text-[11px] font-medium tracking-wider text-[#A0A7B4] uppercase">
            Preset
          </h2>
          <div role="radiogroup" aria-label="Upscale preset" className="space-y-1.5">
            {PRESET_OPTIONS.map((preset) => {
              const selected = item.preset === preset.id;
              return (
                <button
                  key={preset.id}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  disabled={isRunning}
                  onClick={() => onUpdate(item.id, { preset: preset.id })}
                  className={`w-full rounded border px-3 py-2 text-left transition-colors ${
                    selected
                      ? "border-[#E5A032] bg-[#191C21]"
                      : "border-[#23272F] bg-[#0B0C0E] hover:border-[#323844] hover:bg-[#191C21]"
                  } ${isRunning ? "opacity-60 cursor-not-allowed" : ""}`}
                >
                  <div className="flex items-center justify-between">
                    <span className="text-xs font-medium text-[#F5F6F8]">{preset.label}</span>
                    {selected && (
                      <span
                        aria-hidden="true"
                        className="h-1.5 w-1.5 rounded-full bg-[#E5A032]"
                      />
                    )}
                  </div>
                  <p className="mt-0.5 text-[11px] text-[#A0A7B4]">{preset.description}</p>
                </button>
              );
            })}
          </div>
        </section>

        {/* Collapsible Advanced Section */}
        <section aria-label="Advanced encoding options" className="border-t border-[#23272F] pt-3">
          <button
            type="button"
            aria-expanded={advancedOpen}
            aria-controls="inspector-advanced-panel"
            onClick={() => setAdvancedOpen((prev) => !prev)}
            className="flex w-full items-center justify-between py-1 text-left text-[11px] font-medium tracking-wider text-[#A0A7B4] uppercase hover:text-[#F5F6F8]"
          >
            <span>Advanced</span>
            {advancedOpen ? (
              <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
            ) : (
              <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
            )}
          </button>

          {advancedOpen && (
            <div id="inspector-advanced-panel" className="mt-3 space-y-3.5">
              {/* Quality */}
              <div className="space-y-1.5">
                <span className="block text-[11px] text-[#A0A7B4]">Quality</span>
                <div
                  role="radiogroup"
                  aria-label="Output quality"
                  className="grid grid-cols-3 gap-1 rounded border border-[#23272F] bg-[#0B0C0E] p-1"
                >
                  {QUALITY_OPTIONS.map((q) => {
                    const selected = item.quality === q.id;
                    return (
                      <button
                        key={q.id}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        disabled={isRunning}
                        onClick={() => onUpdate(item.id, { quality: q.id })}
                        className={`rounded-xs px-1 py-1 text-[11px] font-medium transition-colors ${
                          selected
                            ? "bg-[#191C21] text-[#F5F6F8] border border-[#323844]"
                            : "text-[#A0A7B4] hover:text-[#F5F6F8]"
                        }`}
                      >
                        {q.label}
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* Container */}
              <div className="space-y-1.5">
                <span className="block text-[11px] text-[#A0A7B4]">Container</span>
                <div
                  role="radiogroup"
                  aria-label="Output container"
                  className="grid grid-cols-2 gap-1 rounded border border-[#23272F] bg-[#0B0C0E] p-1"
                >
                  {(["mkv", "mp4"] as OutputContainer[]).map((c) => {
                    const disabled = (c === "mp4" && !media.mp4Compatible) || isRunning;
                    const selected = item.container === c;
                    return (
                      <button
                        key={c}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        disabled={disabled}
                        title={
                          c === "mp4" && !media.mp4Compatible
                            ? "Source streams are not MP4-compatible"
                            : undefined
                        }
                        onClick={() => onUpdate(item.id, { container: c })}
                        className={`rounded-xs py-1 font-mono text-[11px] uppercase transition-colors ${
                          selected
                            ? "bg-[#191C21] text-[#F5F6F8] border border-[#323844]"
                            : disabled
                              ? "cursor-not-allowed text-[#737B8A]/50"
                              : "text-[#A0A7B4] hover:text-[#F5F6F8]"
                        }`}
                      >
                        {c}
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* Encoder */}
              <div className="space-y-1.5">
                <label htmlFor="inspector-encoder" className="block text-[11px] text-[#A0A7B4]">
                  Encoder
                </label>
                <select
                  id="inspector-encoder"
                  disabled={isRunning}
                  value={item.encoder}
                  onChange={(e) => onUpdate(item.id, { encoder: e.target.value })}
                  className="w-full rounded border border-[#23272F] bg-[#0B0C0E] px-2.5 py-1.5 font-mono text-xs text-[#F5F6F8]"
                >
                  {encoders.map((enc) => (
                    <option key={enc} value={enc}>
                      {enc}
                    </option>
                  ))}
                </select>
              </div>

              {/* GPU selector if multiple GPUs detected */}
              {gpus.length > 1 && (
                <div className="space-y-1.5">
                  <label htmlFor="inspector-gpu" className="block text-[11px] text-[#A0A7B4]">
                    GPU Device
                  </label>
                  <select
                    id="inspector-gpu"
                    disabled={isRunning}
                    value={item.gpuId}
                    onChange={(e) => onUpdate(item.id, { gpuId: Number(e.target.value) })}
                    className="w-full rounded border border-[#23272F] bg-[#0B0C0E] px-2.5 py-1.5 font-mono text-xs text-[#F5F6F8]"
                  >
                    {gpus.map((gpu) => (
                      <option key={gpu.id} value={gpu.id}>
                        {gpu.name}
                      </option>
                    ))}
                  </select>
                </div>
              )}
            </div>
          )}
        </section>
      </div>

      {/* Primary CTA Footer */}
      <div className="shrink-0 border-t border-[#23272F] bg-[#121417] p-4 space-y-2.5">
        {onChooseOutputFolder && (
          <div className="flex items-center justify-between gap-2 rounded border border-[#23272F] bg-[#0B0C0E] px-2.5 py-1.5">
            <div className="min-w-0 flex-1">
              <span className="block text-[10px] font-medium tracking-wider text-[#737B8A] uppercase">
                Export Folder
              </span>
              <span
                className="block truncate font-mono text-[11px] text-[#F5F6F8]"
                title={outputFolder ?? "Ask when scaling starts"}
              >
                {outputFolder ? outputFolder.split(/[\\/]/).filter(Boolean).pop() ?? outputFolder : "Ask when scaling"}
              </span>
            </div>
            <button
              type="button"
              disabled={isRunning}
              onClick={onChooseOutputFolder}
              className="inline-flex shrink-0 items-center gap-1 rounded border border-[#23272F] bg-[#121417] px-2 py-1 text-[11px] font-medium text-[#A0A7B4] transition-colors hover:border-[#323844] hover:text-[#F5F6F8] disabled:opacity-50"
            >
              <FolderOpen className="h-3 w-3 text-[#E5A032]" aria-hidden="true" />
              {outputFolder ? "Change" : "Choose"}
            </button>
          </div>
        )}

        {isRunning ? (
          <button
            type="button"
            onClick={() => onCancel(item.id)}
            className="flex w-full items-center justify-center gap-2 rounded border border-[#F87171]/50 bg-[#191C21] px-4 py-2.5 text-sm font-semibold text-[#F87171] transition-colors hover:bg-[#F87171]/10"
          >
            <Square className="h-3.5 w-3.5 fill-current" aria-hidden="true" />
            Cancel
          </button>
        ) : item.progress.status === "done" && runnableCount === 0 && onRevealOutput ? (
          <button
            type="button"
            onClick={() => onRevealOutput(item.outputPath)}
            className="flex w-full items-center justify-center gap-2 rounded border border-[#34D399]/50 bg-[#191C21] px-4 py-2.5 text-sm font-semibold text-[#34D399] transition-colors hover:bg-[#34D399]/10"
          >
            <FolderOpen className="h-4 w-4" aria-hidden="true" />
            Show Exported Video
          </button>
        ) : (
          <button
            type="button"
            disabled={runnableCount === 0 && !anyRunning}
            onClick={onStartAll}
            className="flex w-full items-center justify-center gap-2 rounded bg-[#E5A032] px-4 py-2.5 text-sm font-semibold text-[#0B0C0E] transition-colors hover:bg-[#EEB24D] active:bg-[#C8861E] disabled:cursor-not-allowed disabled:opacity-45"
          >
            <Play className="h-3.5 w-3.5 fill-current" aria-hidden="true" />
            {queue.length > 1 && runnableCount > 1
              ? `Scale Queue (${runnableCount})`
              : "Scale It"}
          </button>
        )}

        <div
          role="status"
          aria-live="polite"
          className="min-h-4 truncate text-center font-mono text-[11px] tabular-nums text-[#A0A7B4]"
        >
          {isRunning
            ? `Scaling · ${item.progress.percent.toFixed(1)}% · ${item.progress.fps.toFixed(1)} fps`
            : statusMessage}
        </div>
      </div>
    </aside>
  );
}
