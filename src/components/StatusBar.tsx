import { Cpu } from "lucide-react";
import type { SystemCapabilities } from "../types/ipc";

interface StatusBarProps {
  capabilities: SystemCapabilities | null;
  loading: boolean;
}

const TIER_LABELS: Record<1 | 2 | 3, string> = {
  1: "Tier 1 · Vulkan / libplacebo",
  2: "Tier 2 · GPU Shader",
  3: "Tier 3 · CPU Pipeline",
};

export function StatusBar({ capabilities, loading }: StatusBarProps) {
  const activeGpu =
    capabilities?.gpus.find((g) => g.id === capabilities.selectedGpuId) ??
    capabilities?.gpus[0];

  return (
    <footer
      aria-label="Hardware pipeline status"
      className="flex h-7 shrink-0 items-center justify-between border-t border-[#23272F] bg-[#0B0C0E] px-3 font-mono text-[11px] tabular-nums text-[#A0A7B4]"
    >
      <div className="flex items-center gap-3 min-w-0">
        <span className="inline-flex items-center gap-1.5 truncate text-[#F5F6F8]">
          <Cpu className="h-3 w-3 shrink-0 text-[#E5A032]" aria-hidden="true" />
          {loading ? "Detecting GPU..." : (activeGpu?.name ?? "Software Fallback")}
        </span>
        {capabilities && (
          <>
            <span aria-hidden="true" className="text-[#323844]">
              |
            </span>
            <span className="truncate">{TIER_LABELS[capabilities.selectedTier]}</span>
          </>
        )}
      </div>

      <div className="flex items-center gap-3 shrink-0">
        <span className="inline-flex items-center gap-1.5">
          <span
            aria-hidden="true"
            className={`h-1.5 w-1.5 rounded-full ${
              capabilities?.hasRealesrgan ? "bg-[#34D399]" : "bg-[#737B8A]"
            }`}
          />
          <span className={capabilities?.hasRealesrgan ? "text-[#34D399]" : "text-[#A0A7B4]"}>
            {capabilities?.hasRealesrgan ? "AI Engine Ready" : "Shader Mode"}
          </span>
        </span>

        <span aria-hidden="true" className="text-[#323844]">
          |
        </span>

        <div className="flex items-center gap-2">
          <span className="text-[#A0A7B4]">libplacebo</span>
          <span className="inline-flex items-center gap-1.5">
            <span
              aria-hidden="true"
              className={`h-1.5 w-1.5 rounded-full ${
                capabilities?.hasLibplacebo ? "bg-[#34D399]" : "bg-[#737B8A]"
              }`}
            />
            <span className={capabilities?.hasLibplacebo ? "text-[#34D399]" : "text-[#A0A7B4]"}>
              {capabilities?.hasLibplacebo ? "Ready" : "Unavailable"}
            </span>
          </span>
        </div>
      </div>
    </footer>
  );
}
