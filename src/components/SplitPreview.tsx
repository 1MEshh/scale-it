import { useCallback, useEffect, useRef, useState } from "react";
import {
  FolderPlus,
  Loader2,
  MoveHorizontal,
  RotateCcw,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import type { PreviewState, QueueItem } from "../hooks/useUpscaler";
import { formatTimestamp, TARGET_LABELS } from "../utils/format";

interface SplitPreviewProps {
  item: QueueItem;
  preview: PreviewState | null;
  previewLoading: boolean;
  previewError: string | null;
  timestampSec: number;
  onTimestampChange: (sec: number) => void;
  onAddMore: () => void;
}

interface PanOffset {
  x: number;
  y: number;
}

type DragMode = "none" | "split" | "pan";

const MIN_ZOOM = 1;
const MAX_ZOOM = 4;
const BUTTON_ZOOM_STEP = 0.5;
const WHEEL_ZOOM_STEP = 0.25;

function clampZoom(value: number): number {
  const rounded = Math.round(value * 100) / 100;
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, rounded));
}

export function SplitPreview({
  item,
  preview,
  previewLoading,
  previewError,
  timestampSec,
  onTimestampChange,
  onAddMore,
}: SplitPreviewProps) {
  const [splitPercent, setSplitPercent] = useState<number>(50);
  const [zoom, setZoom] = useState<number>(1);
  const [pan, setPan] = useState<PanOffset>({ x: 0, y: 0 });
  const [dragMode, setDragMode] = useState<DragMode>("none");

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const zoomRef = useRef<number>(zoom);
  zoomRef.current = zoom;
  const panOriginRef = useRef<{
    clientX: number;
    clientY: number;
    panX: number;
    panY: number;
  }>({ clientX: 0, clientY: 0, panX: 0, panY: 0 });

  const clampPan = useCallback((nextPan: PanOffset, targetZoom: number): PanOffset => {
    if (targetZoom <= MIN_ZOOM) {
      return { x: 0, y: 0 };
    }
    const rect = viewportRef.current?.getBoundingClientRect();
    const width = rect && rect.width > 0 ? rect.width : 800;
    const height = rect && rect.height > 0 ? rect.height : 450;
    const maxX = ((targetZoom - 1) * width) / 2;
    const maxY = ((targetZoom - 1) * height) / 2;
    return {
      x: Math.min(maxX, Math.max(-maxX, nextPan.x)),
      y: Math.min(maxY, Math.max(-maxY, nextPan.y)),
    };
  }, []);

  const applyZoom = useCallback(
    (updater: number | ((prev: number) => number)) => {
      const current = zoomRef.current;
      const raw = typeof updater === "function" ? updater(current) : updater;
      const nextZoom = clampZoom(raw);
      zoomRef.current = nextZoom;
      setZoom(nextZoom);
      if (nextZoom <= MIN_ZOOM) {
        setPan({ x: 0, y: 0 });
      } else {
        setPan((prevPan) => clampPan(prevPan, nextZoom));
      }
    },
    [clampPan],
  );

  const resetView = useCallback(() => {
    zoomRef.current = MIN_ZOOM;
    setZoom(MIN_ZOOM);
    setPan({ x: 0, y: 0 });
  }, []);

  useEffect(() => {
    resetView();
  }, [item.id, resetView]);

  const updateSplitFromClientX = useCallback((clientX: number) => {
    const el = viewportRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return;
    const pct = ((clientX - rect.left) / rect.width) * 100;
    setSplitPercent(Math.min(100, Math.max(0, pct)));
  }, []);

  const handleViewportPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    if (zoomRef.current > MIN_ZOOM) {
      setDragMode("pan");
      panOriginRef.current = {
        clientX: e.clientX,
        clientY: e.clientY,
        panX: pan.x,
        panY: pan.y,
      };
    } else {
      setDragMode("split");
      updateSplitFromClientX(e.clientX);
    }
  };

  const handleViewportPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (dragMode === "pan") {
      const dx = e.clientX - panOriginRef.current.clientX;
      const dy = e.clientY - panOriginRef.current.clientY;
      setPan(
        clampPan(
          {
            x: panOriginRef.current.panX + dx,
            y: panOriginRef.current.panY + dy,
          },
          zoomRef.current,
        ),
      );
    } else if (dragMode === "split") {
      updateSplitFromClientX(e.clientX);
    }
  };

  const handleViewportPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (dragMode !== "none") {
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
      setDragMode("none");
    }
  };

  const handleDividerPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    setDragMode("split");
    updateSplitFromClientX(e.clientX);
  };

  const handleDividerPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (dragMode !== "split") return;
    e.stopPropagation();
    updateSplitFromClientX(e.clientX);
  };

  const handleDividerPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    setDragMode("none");
  };

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    e.preventDefault();
    if (e.deltaY === 0) return;
    const delta = e.deltaY < 0 ? WHEEL_ZOOM_STEP : -WHEEL_ZOOM_STEP;
    applyZoom((prev) => prev + delta);
  };

  const handleSectionKeyDown = (e: React.KeyboardEvent<HTMLElement>) => {
    const target = e.target;
    if (
      target instanceof HTMLInputElement ||
      target instanceof HTMLSelectElement ||
      target instanceof HTMLTextAreaElement
    ) {
      return;
    }
    if (e.key === "+" || e.key === "=") {
      e.preventDefault();
      applyZoom((prev) => prev + BUTTON_ZOOM_STEP);
    } else if (e.key === "-" || e.key === "_") {
      e.preventDefault();
      applyZoom((prev) => prev - BUTTON_ZOOM_STEP);
    } else if (e.key === "0") {
      e.preventDefault();
      resetView();
    }
  };

  const handleSliderKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? 10 : 2;
    if (e.key === "ArrowLeft") {
      e.preventDefault();
      setSplitPercent((prev) => Math.max(0, prev - step));
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      setSplitPercent((prev) => Math.min(100, prev + step));
    } else if (e.key === "Home") {
      e.preventDefault();
      setSplitPercent(0);
    } else if (e.key === "End") {
      e.preventDefault();
      setSplitPercent(100);
    }
  };

  const duration = Math.max(item.media.durationSec, 0.1);
  const isTransformed = zoom > MIN_ZOOM || pan.x !== 0 || pan.y !== 0;
  const zoomPercent = Math.round(zoom * 100);
  const viewportCursor =
    zoom > MIN_ZOOM
      ? dragMode === "pan"
        ? "cursor-grabbing"
        : "cursor-grab"
      : "cursor-ew-resize";

  return (
    <section
      aria-label="Frame comparison preview"
      onKeyDown={handleSectionKeyDown}
      className="flex flex-1 min-h-0 flex-col bg-[#0B0C0E]"
    >
      {/* Top toolbar */}
      <header className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-[#23272F] bg-[#121417] px-3">
        <div className="flex items-center gap-2.5 min-w-0">
          <button
            type="button"
            onClick={onAddMore}
            className="inline-flex items-center gap-1.5 rounded border border-[#23272F] bg-[#0B0C0E] px-2 py-1 text-xs font-medium text-[#A0A7B4] transition-colors hover:border-[#323844] hover:text-[#F5F6F8]"
          >
            <FolderPlus className="h-3.5 w-3.5 text-[#E5A032]" aria-hidden="true" />
            Add
          </button>
          <span className="truncate text-xs font-medium text-[#F5F6F8]" title={item.media.fileName}>
            {item.media.fileName}
          </span>
          <span className="shrink-0 rounded border border-[#23272F] bg-[#0B0C0E] px-1.5 py-0.5 font-mono text-[11px] tabular-nums text-[#A0A7B4]">
            {item.media.height}p → {TARGET_LABELS[item.target]}
          </span>
        </div>

        <div className="flex items-center gap-2.5 shrink-0">
          {previewLoading ? (
            <span className="inline-flex items-center gap-1.5 font-mono text-[11px] text-[#E5A032]">
              <Loader2 className="h-3 w-3 animate-spin" aria-hidden="true" />
              Rendering frame
            </span>
          ) : preview ? (
            <span className="font-mono text-[11px] tabular-nums text-[#A0A7B4]">
              {preview.renderMs} ms
            </span>
          ) : null}

          <div
            role="group"
            aria-label="Pixel-inspector zoom controls"
            className="inline-flex items-center rounded border border-[#23272F] bg-[#0B0C0E] p-0.5"
          >
            <button
              type="button"
              aria-label="Zoom out"
              title="Zoom out (-)"
              disabled={zoom <= MIN_ZOOM}
              onClick={() => applyZoom((prev) => prev - BUTTON_ZOOM_STEP)}
              className="inline-flex h-6 w-6 items-center justify-center rounded-xs text-[#A0A7B4] transition-colors hover:bg-[#191C21] hover:text-[#F5F6F8] disabled:cursor-not-allowed disabled:opacity-40"
            >
              <ZoomOut className="h-3 w-3" aria-hidden="true" />
            </button>

            <span
              aria-label="Zoom level"
              aria-live="polite"
              className="w-11 text-center font-mono text-[11px] tabular-nums text-[#F5F6F8]"
            >
              {zoomPercent}%
            </span>

            <button
              type="button"
              aria-label="Zoom in"
              title="Zoom in (+)"
              disabled={zoom >= MAX_ZOOM}
              onClick={() => applyZoom((prev) => prev + BUTTON_ZOOM_STEP)}
              className="inline-flex h-6 w-6 items-center justify-center rounded-xs text-[#A0A7B4] transition-colors hover:bg-[#191C21] hover:text-[#F5F6F8] disabled:cursor-not-allowed disabled:opacity-40"
            >
              <ZoomIn className="h-3 w-3" aria-hidden="true" />
            </button>

            <span aria-hidden="true" className="mx-1 h-3.5 w-px bg-[#23272F]" />

            <button
              type="button"
              aria-pressed={zoom === 2}
              onClick={() => applyZoom((prev) => (prev === 2 ? 1 : 2))}
              className={`inline-flex h-6 items-center rounded-xs px-2 font-mono text-[11px] tabular-nums transition-colors ${
                zoom === 2
                  ? "bg-[#191C21] text-[#E5A032]"
                  : "text-[#A0A7B4] hover:text-[#F5F6F8]"
              }`}
            >
              200%
            </button>
            <button
              type="button"
              aria-pressed={zoom === 4}
              onClick={() => applyZoom((prev) => (prev === 4 ? 1 : 4))}
              className={`inline-flex h-6 items-center rounded-xs px-2 font-mono text-[11px] tabular-nums transition-colors ${
                zoom === 4
                  ? "bg-[#191C21] text-[#E5A032]"
                  : "text-[#A0A7B4] hover:text-[#F5F6F8]"
              }`}
            >
              400%
            </button>

            {isTransformed && (
              <>
                <span aria-hidden="true" className="mx-1 h-3.5 w-px bg-[#23272F]" />
                <button
                  type="button"
                  aria-label="Reset zoom and pan"
                  title="Reset view (0)"
                  onClick={resetView}
                  className="inline-flex h-6 items-center gap-1 rounded-xs px-2 font-mono text-[11px] text-[#A0A7B4] transition-colors hover:bg-[#191C21] hover:text-[#F5F6F8]"
                >
                  <RotateCcw className="h-3 w-3" aria-hidden="true" />
                  Reset
                </button>
              </>
            )}
          </div>
        </div>
      </header>

      {/* Split comparison viewport */}
      <div
        ref={viewportRef}
        tabIndex={0}
        aria-label="Comparison preview viewport. Use mouse wheel or plus and minus keys to zoom, drag to pan when zoomed, and zero to reset."
        onPointerDown={handleViewportPointerDown}
        onPointerMove={handleViewportPointerMove}
        onPointerUp={handleViewportPointerUp}
        onPointerCancel={handleViewportPointerUp}
        onWheel={handleWheel}
        className={`relative flex flex-1 min-h-0 items-center justify-center overflow-hidden bg-[#0B0C0E] select-none focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-[#E5A032] ${viewportCursor}`}
      >
        {preview ? (
          <>
            {/* Upscaled (After) — full right layer */}
            <img
              src={preview.upscaledSrc}
              alt={`Upscaled ${TARGET_LABELS[item.target]} preview frame`}
              draggable={false}
              style={{ transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})` }}
              className={`pointer-events-none h-full w-full object-contain ${
                dragMode === "pan" ? "transition-none" : "transition-transform duration-150"
              }`}
            />

            {/* Original (Before) — clipped left layer */}
            <div
              aria-hidden="true"
              style={{ clipPath: `inset(0 ${100 - splitPercent}% 0 0)` }}
              className="pointer-events-none absolute inset-0 flex items-center justify-center"
            >
              <img
                src={preview.originalSrc}
                alt=""
                draggable={false}
                style={{ transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})` }}
                className={`h-full w-full object-contain ${
                  dragMode === "pan" ? "transition-none" : "transition-transform duration-150"
                }`}
              />
            </div>
          </>
        ) : (
          <div className="flex flex-col items-center gap-2 text-center px-6">
            {previewLoading ? (
              <>
                <Loader2 className="h-5 w-5 animate-spin text-[#E5A032]" aria-hidden="true" />
                <p className="font-mono text-xs text-[#A0A7B4]">
                  Generating comparison frame...
                </p>
              </>
            ) : previewError ? (
              <p className="font-mono text-xs text-[#F87171]">{previewError}</p>
            ) : (
              <p className="font-mono text-xs text-[#A0A7B4]">
                Frame preview available in desktop runtime ({item.media.width}×{item.media.height})
              </p>
            )}
          </div>
        )}

        {/* Corner Before / After tags */}
        <span
          aria-hidden="true"
          className="pointer-events-none absolute top-3 left-3 rounded border border-[#23272F] bg-[#0B0C0E]/85 px-2 py-0.5 font-mono text-[10px] tracking-wider text-[#A0A7B4] uppercase"
        >
          Before · {item.media.height}p
        </span>
        <span
          aria-hidden="true"
          className="pointer-events-none absolute top-3 right-3 rounded border border-[#23272F] bg-[#0B0C0E]/85 px-2 py-0.5 font-mono text-[10px] tracking-wider text-[#E5A032] uppercase"
        >
          After · {TARGET_LABELS[item.target]}
        </span>

        {/* Draggable & keyboard-accessible split divider */}
        <div
          role="slider"
          tabIndex={0}
          aria-label="Before and after comparison split"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={Math.round(splitPercent)}
          onPointerDown={handleDividerPointerDown}
          onPointerMove={handleDividerPointerMove}
          onPointerUp={handleDividerPointerUp}
          onPointerCancel={handleDividerPointerUp}
          onKeyDown={handleSliderKeyDown}
          style={{ left: `${splitPercent}%` }}
          className="absolute inset-y-0 z-10 flex w-5 -translate-x-1/2 cursor-ew-resize justify-center focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#E5A032]"
        >
          <div aria-hidden="true" className="h-full w-0.5 bg-[#E5A032]" />
          <div
            aria-hidden="true"
            className="absolute top-1/2 left-1/2 flex h-7 w-7 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full border border-[#E5A032] bg-[#0B0C0E] text-[#E5A032]"
          >
            <MoveHorizontal className="h-3.5 w-3.5" />
          </div>
        </div>
      </div>

      {/* Timestamp scrubber bar */}
      <div className="flex h-10 shrink-0 items-center gap-3 border-t border-[#23272F] bg-[#121417] px-3">
        <span className="font-mono text-[11px] tabular-nums text-[#A0A7B4] uppercase tracking-wider">
          Frame
        </span>
        <input
          type="range"
          aria-label="Preview timestamp"
          min={0}
          max={duration}
          step={0.1}
          value={Math.min(timestampSec, duration)}
          onChange={(e) => onTimestampChange(Number(e.target.value))}
          className="cinema-scrubber flex-1"
        />
        <span className="font-mono text-[11px] tabular-nums text-[#F5F6F8] shrink-0">
          {formatTimestamp(timestampSec)}{" "}
          <span className="text-[#A0A7B4]">/ {formatTimestamp(item.media.durationSec)}</span>
        </span>
      </div>
    </section>
  );
}
