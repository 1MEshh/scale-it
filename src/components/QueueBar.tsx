import { AlertCircle, CheckCircle2, Clock, FolderOpen, Loader2, X, XCircle } from "lucide-react";
import type { QueueItem } from "../hooks/useUpscaler";
import { formatEta, TARGET_LABELS } from "../utils/format";

interface QueueBarProps {
  queue: QueueItem[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onCancel: (id: string) => void;
  onRemove: (id: string) => void;
  onRevealOutput: (path: string) => void;
}

export function QueueBar({
  queue,
  selectedId,
  onSelect,
  onCancel,
  onRemove,
  onRevealOutput,
}: QueueBarProps) {
  const hasActiveOrFinished = queue.some((item) => item.progress.status !== "queued");
  if (queue.length < 2 && !hasActiveOrFinished) {
    return null;
  }

  return (
    <section
      aria-label="Render queue"
      className="max-h-44 shrink-0 overflow-y-auto border-t border-[#23272F] bg-[#121417]"
    >
      <ul className="divide-y divide-[#23272F]">
        {queue.map((item) => {
          const { status, percent, fps, etaSec, error } = item.progress;
          const isSelected = item.id === selectedId;
          const barColor =
            status === "done"
              ? "bg-[#34D399]"
              : status === "error"
                ? "bg-[#F87171]"
                : "bg-[#E5A032]";

          return (
            <li
              key={item.id}
              className={`flex items-center gap-3 px-3 py-2 transition-colors ${
                isSelected ? "bg-[#191C21]" : "hover:bg-[#191C21]/60"
              }`}
            >
              {/* Select item button */}
              <button
                type="button"
                onClick={() => onSelect(item.id)}
                className="flex flex-1 min-w-0 items-center gap-2.5 text-left"
              >
                {status === "running" && (
                  <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-[#E5A032]" aria-hidden="true" />
                )}
                {status === "done" && (
                  <CheckCircle2 className="h-3.5 w-3.5 shrink-0 text-[#34D399]" aria-hidden="true" />
                )}
                {status === "error" && (
                  <AlertCircle className="h-3.5 w-3.5 shrink-0 text-[#F87171]" aria-hidden="true" />
                )}
                {status === "cancelled" && (
                  <XCircle className="h-3.5 w-3.5 shrink-0 text-[#737B8A]" aria-hidden="true" />
                )}
                {status === "queued" && (
                  <Clock className="h-3.5 w-3.5 shrink-0 text-[#A0A7B4]" aria-hidden="true" />
                )}

                <span className="truncate text-xs font-medium text-[#F5F6F8]">
                  {item.media.fileName}
                </span>
                <span className="shrink-0 rounded border border-[#23272F] bg-[#0B0C0E] px-1.5 py-0.5 font-mono text-[10px] tabular-nums text-[#A0A7B4]">
                  {TARGET_LABELS[item.target]}
                </span>
              </button>

              {/* Progress bar + tabular telemetry */}
              <div className="flex w-56 shrink-0 items-center gap-2.5">
                <div
                  role="progressbar"
                  aria-label={`${item.media.fileName} progress`}
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={Math.round(percent)}
                  className="h-1.5 flex-1 overflow-hidden rounded-full bg-[#0B0C0E]"
                >
                  <div
                    style={{ width: `${Math.min(100, Math.max(0, percent))}%` }}
                    className={`h-full transition-[width] duration-150 ${barColor}`}
                  />
                </div>
                <span className="w-11 text-right font-mono text-[11px] tabular-nums text-[#F5F6F8]">
                  {status === "done" ? "100%" : `${percent.toFixed(0)}%`}
                </span>
              </div>

              <div className="hidden sm:flex w-32 shrink-0 items-center justify-end gap-2 font-mono text-[11px] tabular-nums text-[#A0A7B4]">
                {status === "running" ? (
                  <>
                    <span>{fps.toFixed(1)} fps</span>
                    <span className="text-[#737B8A]">·</span>
                    <span>{formatEta(etaSec)}</span>
                  </>
                ) : status === "error" ? (
                  <span className="truncate text-[#F87171]" title={error || "Upscale failed"}>
                    {error ? error : "Upscale failed"}
                  </span>
                ) : (
                  <span className="capitalize">{status}</span>
                )}
              </div>

              {/* Row action */}
              <div className="flex shrink-0 items-center gap-1">
                {status === "done" && (
                  <button
                    type="button"
                    onClick={() => onRevealOutput(item.outputPath)}
                    className="inline-flex items-center gap-1 rounded border border-[#23272F] bg-[#0B0C0E] px-2 py-1 text-[11px] font-medium text-[#34D399] transition-colors hover:border-[#323844] hover:bg-[#191C21]"
                  >
                    <FolderOpen className="h-3 w-3" aria-hidden="true" />
                    Show in Folder
                  </button>
                )}
                {status === "running" ? (
                  <button
                    type="button"
                    aria-label={`Cancel ${item.media.fileName}`}
                    onClick={() => onCancel(item.id)}
                    className="rounded p-1 text-[#A0A7B4] transition-colors hover:bg-[#0B0C0E] hover:text-[#F87171]"
                  >
                    <X className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                ) : (
                  <button
                    type="button"
                    aria-label={`Remove ${item.media.fileName}`}
                    onClick={() => onRemove(item.id)}
                    className="rounded p-1 text-[#737B8A] transition-colors hover:bg-[#0B0C0E] hover:text-[#F5F6F8]"
                  >
                    <X className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                )}
              </div>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
