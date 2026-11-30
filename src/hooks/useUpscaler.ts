import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  JobProgressEvent,
  MediaInfo,
  OutputContainer,
  PreviewResult,
  QualityTier,
  SystemCapabilities,
  TargetResolution,
  UpscalePreset,
  UpscaleRequest,
} from "../types/ipc";

export interface QueueItem {
  id: string;
  media: MediaInfo;
  target: TargetResolution;
  preset: UpscalePreset;
  quality: QualityTier;
  container: OutputContainer;
  encoder: string;
  gpuId: number;
  outputPath: string;
  progress: JobProgressEvent;
}

export interface PreviewState {
  originalSrc: string;
  upscaledSrc: string;
  renderMs: number;
}

export type QueueItemPatch = Partial<
  Pick<QueueItem, "target" | "preset" | "quality" | "container" | "encoder" | "gpuId" | "outputPath">
>;

const SUPPORTED_EXTENSIONS = new Set(["mp4", "mkv", "mov", "webm", "avi", "m4v", "ts", "mts"]);

const FALLBACK_CAPABILITIES: SystemCapabilities = {
  ffmpegPath: "ffmpeg",
  ffprobePath: "ffprobe",
  hasLibplacebo: false,
  hasRealesrgan: false,
  realesrganPath: null,
  gpus: [
    {
      id: 0,
      name: "Software Pipeline (Preview Mode)",
      vendor: "software",
      discrete: false,
    },
  ],
  selectedGpuId: 0,
  supportedEncoders: ["libx264", "libx265"],
  selectedTier: 3,
};

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function getExtension(filePath: string): string {
  const dotIdx = filePath.lastIndexOf(".");
  if (dotIdx === -1) return "";
  return filePath.slice(dotIdx + 1).toLowerCase();
}

function pickDefaultTarget(sourceHeight: number): TargetResolution {
  if (sourceHeight < 1080) return "1080p";
  if (sourceHeight < 1440) return "2k";
  return "4k";
}

const OUTPUT_FOLDER_STORAGE_KEY = "scaleit.outputFolder";

function loadStoredOutputFolder(): string | null {
  try {
    const val = window.localStorage.getItem(OUTPUT_FOLDER_STORAGE_KEY);
    return val && val.trim().length > 0 ? val.trim() : null;
  } catch {
    return null;
  }
}

function saveStoredOutputFolder(folder: string): void {
  try {
    window.localStorage.setItem(OUTPUT_FOLDER_STORAGE_KEY, folder);
  } catch {
    // Ignore storage restriction
  }
}

function joinFolderAndFile(folder: string, fileName: string): string {
  const trimmed = folder.replace(/[\\/]+$/, "");
  const sep = trimmed.includes("\\") ? "\\" : "/";
  return `${trimmed}${sep}${fileName}`;
}

function buildOutputPath(
  inputPath: string,
  target: TargetResolution,
  container: OutputContainer,
  outputFolder?: string | null,
): string {
  const sepIdx = Math.max(inputPath.lastIndexOf("/"), inputPath.lastIndexOf("\\"));
  const dir = sepIdx >= 0 ? inputPath.slice(0, sepIdx + 1) : "";
  const file = sepIdx >= 0 ? inputPath.slice(sepIdx + 1) : inputPath;
  const dotIdx = file.lastIndexOf(".");
  const stem = dotIdx > 0 ? file.slice(0, dotIdx) : file;
  const outName = `${stem}_${target}.${container}`;
  if (outputFolder && outputFolder.trim().length > 0) {
    return joinFolderAndFile(outputFolder, outName);
  }
  return `${dir}${outName}`;
}

function createId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `job_${Date.now()}_${Math.random().toString(36).slice(2, 9)}`;
}

export function useUpscaler() {
  const [capabilities, setCapabilities] = useState<SystemCapabilities | null>(null);
  const [capabilitiesLoading, setCapabilitiesLoading] = useState<boolean>(true);
  const [queue, setQueue] = useState<QueueItem[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [timestampSec, setTimestampSec] = useState<number>(0);
  const [preview, setPreview] = useState<PreviewState | null>(null);
  const [previewLoading, setPreviewLoading] = useState<boolean>(false);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [isDraggingOver, setIsDraggingOver] = useState<boolean>(false);
  const [statusMessage, setStatusMessage] = useState<string>("");
  const [outputFolder, setOutputFolder] = useState<string | null>(() => loadStoredOutputFolder());

  const outputFolderRef = useRef<string | null>(outputFolder);
  outputFolderRef.current = outputFolder;

  const previewSeqRef = useRef<number>(0);
  const capabilitiesRef = useRef<SystemCapabilities | null>(null);
  capabilitiesRef.current = capabilities;

  const queueRef = useRef<QueueItem[]>([]);
  queueRef.current = queue;

  const selectedItem = useMemo(
    () => queue.find((item) => item.id === selectedId) ?? null,
    [queue, selectedId],
  );

  // Detect system hardware and FFmpeg/libplacebo capabilities on mount
  useEffect(() => {
    let cancelled = false;
    async function detect() {
      setCapabilitiesLoading(true);
      try {
        if (!isTauriRuntime()) {
          if (!cancelled) {
            setCapabilities(FALLBACK_CAPABILITIES);
          }
          return;
        }
        const caps = await invoke<SystemCapabilities>("detect_capabilities");
        if (!cancelled) {
          setCapabilities(caps);
          const bestEncoder = caps.supportedEncoders[0];
          if (bestEncoder) {
            setQueue((prev) =>
              prev.map((item) =>
                item.progress.status === "queued" && item.encoder === "libx264"
                  ? {
                      ...item,
                      encoder: bestEncoder,
                      gpuId: caps.selectedGpuId,
                    }
                  : item,
              ),
            );
          }
        }
      } catch {
        if (!cancelled) {
          setCapabilities(FALLBACK_CAPABILITIES);
        }
      } finally {
        if (!cancelled) {
          setCapabilitiesLoading(false);
        }
      }
    }
    void detect();
    return () => {
      cancelled = true;
    };
  }, []);

  const addFiles = useCallback(async (paths: string[]) => {
    const validPaths = paths.filter((p) => SUPPORTED_EXTENSIONS.has(getExtension(p)));
    if (validPaths.length === 0) {
      setStatusMessage("No supported video files found.");
      return;
    }

    const existingPaths = new Set(queueRef.current.map((item) => item.media.path));
    const uniquePaths = validPaths.filter((p) => !existingPaths.has(p));
    if (uniquePaths.length === 0) {
      setStatusMessage("Selected video is already in the queue.");
      return;
    }

    const caps = capabilitiesRef.current ?? FALLBACK_CAPABILITIES;
    const defaultEncoder = caps.supportedEncoders[0] ?? "libx264";
    const defaultGpuId = caps.selectedGpuId;

    const probedItems: QueueItem[] = [];
    for (const filePath of uniquePaths) {
      try {
        const media = isTauriRuntime()
          ? await invoke<MediaInfo>("probe_media", { path: filePath })
          : {
              path: filePath,
              fileName: filePath.split(/[\\/]/).pop() ?? filePath,
              width: 1280,
              height: 720,
              displayAspectRatio: "16:9",
              fps: 24,
              durationSec: 60,
              fileSizeBytes: 0,
              codec: "h264",
              pixFmt: "yuv420p",
              bitDepth: 8 as const,
              colorSpace: "bt709",
              colorPrimaries: "bt709",
              colorTransfer: "bt709",
              isHdr10: false,
              isDolbyVision: false,
              isInterlaced: false,
              audioStreams: 1,
              subtitleStreams: 0,
              mp4Compatible: true,
            };

        const id = createId();
        const target = pickDefaultTarget(media.height);
        const container: OutputContainer = "mkv";
        probedItems.push({
          id,
          media,
          target,
          preset: "cinema",
          quality: "high",
          container,
          encoder: defaultEncoder,
          gpuId: defaultGpuId,
          outputPath: buildOutputPath(media.path, target, container, outputFolderRef.current),
          progress: {
            id,
            percent: 0,
            fps: 0,
            etaSec: null,
            status: "queued",
          },
        });
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        setStatusMessage(`Failed to inspect file: ${msg}`);
      }
    }

    if (probedItems.length === 0) return;

    setQueue((prev) => [...prev, ...probedItems]);
    const first = probedItems[0];
    setSelectedId((prevSelected) => prevSelected ?? first.id);
    setTimestampSec((prevTs) => {
      if (queueRef.current.length === 0) {
        return Math.min(Math.max(first.media.durationSec * 0.25, 0), first.media.durationSec);
      }
      return prevTs;
    });
    setStatusMessage(
      probedItems.length === 1
        ? `Loaded ${first.media.fileName}`
        : `Added ${probedItems.length} videos to queue`,
    );
  }, []);

  const openFileDialog = useCallback(async () => {
    if (!isTauriRuntime()) {
      setStatusMessage("File dialog requires Tauri desktop runtime.");
      return;
    }
    try {
      const selected = await open({
        multiple: true,
        filters: [
          {
            name: "Video Files",
            extensions: ["mp4", "mkv", "mov", "webm", "avi", "m4v", "ts", "mts"],
          },
        ],
      });
      if (!selected) return;
      const paths = Array.isArray(selected) ? selected : [selected];
      await addFiles(paths);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setStatusMessage(`Unable to open file dialog: ${msg}`);
    }
  }, [addFiles]);

  // Listen for native Tauri drag-and-drop events
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    let unlistenFn: (() => void) | undefined;

    getCurrentWebview()
      .onDragDropEvent((event) => {
        if (disposed) return;
        const payload = event.payload;
        if (payload.type === "enter" || payload.type === "over") {
          setIsDraggingOver(true);
        } else if (payload.type === "leave") {
          setIsDraggingOver(false);
        } else if (payload.type === "drop") {
          setIsDraggingOver(false);
          if (payload.paths && payload.paths.length > 0) {
            void addFiles(payload.paths);
          }
        }
      })
      .then((unlisten) => {
        if (disposed) {
          unlisten();
        } else {
          unlistenFn = unlisten;
        }
      })
      .catch(() => {
        // Ignore if webview drag-drop is unavailable
      });

    return () => {
      disposed = true;
      unlistenFn?.();
    };
  }, [addFiles]);

  // Listen for backend job progress events
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    let unlistenFn: (() => void) | undefined;

    listen<JobProgressEvent>("job-progress", (event) => {
      if (disposed) return;
      const update = event.payload;
      setQueue((prev) =>
        prev.map((item) =>
          item.id === update.id
            ? {
                ...item,
                outputPath: update.outputPath ?? item.outputPath,
                progress: update,
              }
            : item,
        ),
      );
      if (update.status === "done") {
        setStatusMessage("Upscale completed — ready in Export Folder.");
      } else if (update.status === "error") {
        setStatusMessage(update.error ? `Upscale failed: ${update.error}` : "Upscale failed.");
      }
    })
      .then((unlisten) => {
        if (disposed) {
          unlisten();
        } else {
          unlistenFn = unlisten;
        }
      })
      .catch(() => {
        // Ignore outside Tauri
      });

    return () => {
      disposed = true;
      unlistenFn?.();
    };
  }, []);

  const selectItem = useCallback((id: string) => {
    setSelectedId(id);
    const targetItem = queueRef.current.find((item) => item.id === id);
    if (targetItem) {
      const defaultTs = Math.min(
        Math.max(targetItem.media.durationSec * 0.25, 0),
        targetItem.media.durationSec,
      );
      setTimestampSec(defaultTs);
    }
  }, []);

  const updateItemSettings = useCallback((id: string, patch: QueueItemPatch) => {
    setQueue((prev) =>
      prev.map((item) => {
        if (item.id !== id) return item;
        const nextTarget = patch.target ?? item.target;
        const nextContainer = patch.container ?? item.container;
        const shouldRebuildPath =
          patch.outputPath === undefined &&
          (patch.target !== undefined || patch.container !== undefined);
        const shouldResetStatus =
          item.progress.status !== "running" &&
          item.progress.status !== "queued" &&
          (patch.target !== undefined ||
            patch.preset !== undefined ||
            patch.quality !== undefined ||
            patch.container !== undefined ||
            patch.encoder !== undefined);
        return {
          ...item,
          ...patch,
          outputPath: shouldRebuildPath
            ? buildOutputPath(item.media.path, nextTarget, nextContainer, outputFolderRef.current)
            : (patch.outputPath ?? item.outputPath),
          progress: shouldResetStatus
            ? {
                id: item.id,
                percent: 0,
                fps: 0,
                etaSec: null,
                status: "queued",
              }
            : item.progress,
        };
      }),
    );
  }, []);

  // Debounced live split-frame preview generation
  const previewInputPath = selectedItem?.media.path ?? null;
  const previewTarget = selectedItem?.target ?? null;
  const previewPreset = selectedItem?.preset ?? null;

  useEffect(() => {
    if (!previewInputPath || !previewTarget || !previewPreset) {
      setPreview(null);
      setPreviewError(null);
      setPreviewLoading(false);
      return;
    }

    if (!isTauriRuntime()) {
      setPreview(null);
      setPreviewLoading(false);
      return;
    }

    const seq = ++previewSeqRef.current;
    setPreviewLoading(true);
    setPreviewError(null);

    const timer = window.setTimeout(async () => {
      try {
        const result = await invoke<PreviewResult>("generate_preview", {
          inputPath: previewInputPath,
          timestampSec,
          target: previewTarget,
          preset: previewPreset,
        });
        if (previewSeqRef.current !== seq) return;
        setPreview({
          originalSrc: convertFileSrc(result.originalPath),
          upscaledSrc: convertFileSrc(result.upscaledPath),
          renderMs: result.renderMs,
        });
      } catch (err) {
        if (previewSeqRef.current !== seq) return;
        const msg = err instanceof Error ? err.message : String(err);
        setPreviewError(msg);
      } finally {
        if (previewSeqRef.current === seq) {
          setPreviewLoading(false);
        }
      }
    }, 200);

    return () => {
      window.clearTimeout(timer);
    };
  }, [previewInputPath, previewTarget, previewPreset, timestampSec]);

  const chooseOutputFolder = useCallback(async (): Promise<string | null> => {
    if (!isTauriRuntime()) {
      setStatusMessage("Folder picker requires Tauri desktop runtime.");
      return null;
    }
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Choose export folder for upscaled videos",
        defaultPath: outputFolderRef.current ?? undefined,
      });
      if (!selected || Array.isArray(selected)) return null;
      setOutputFolder(selected);
      outputFolderRef.current = selected;
      saveStoredOutputFolder(selected);
      setQueue((prev) =>
        prev.map((item) => ({
          ...item,
          outputPath: buildOutputPath(item.media.path, item.target, item.container, selected),
        })),
      );
      setStatusMessage(`Export folder: ${selected}`);
      return selected;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setStatusMessage(`Unable to choose folder: ${msg}`);
      return null;
    }
  }, []);

  const startAll = useCallback(async () => {
    const runnable = queueRef.current.filter(
      (item) =>
        item.progress.status === "queued" ||
        item.progress.status === "cancelled" ||
        item.progress.status === "error",
    );
    if (runnable.length === 0) return;

    let activeFolder = outputFolderRef.current;
    if (isTauriRuntime() && !activeFolder) {
      activeFolder = await chooseOutputFolder();
      if (!activeFolder) {
        setStatusMessage("Select an export folder to start scaling.");
        return;
      }
    }

    const runnableIds = new Set(runnable.map((r) => r.id));
    const prepared = runnable.map((item) => ({
      ...item,
      outputPath: activeFolder
        ? buildOutputPath(item.media.path, item.target, item.container, activeFolder)
        : item.outputPath,
    }));

    setQueue((prev) =>
      prev.map((item) => {
        if (!runnableIds.has(item.id)) return item;
        const updated = prepared.find((p) => p.id === item.id);
        return {
          ...item,
          outputPath: updated ? updated.outputPath : item.outputPath,
          progress: {
            id: item.id,
            percent: 0,
            fps: 0,
            etaSec: null,
            status: "running",
          },
        };
      }),
    );
    setStatusMessage(
      prepared.length === 1
        ? `Scaling ${prepared[0].media.fileName}`
        : `Scaling ${prepared.length} queued videos`,
    );

    if (!isTauriRuntime()) return;

    for (const item of prepared) {
      const request: UpscaleRequest = {
        id: item.id,
        inputPath: item.media.path,
        outputPath: item.outputPath,
        target: item.target,
        preset: item.preset,
        quality: item.quality,
        container: item.container,
        encoder: item.encoder,
        gpuId: item.gpuId,
      };
      try {
        await invoke("enqueue_job", { request });
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        setStatusMessage(`Upscale failed: ${msg}`);
        setQueue((prev) =>
          prev.map((q) =>
            q.id === item.id
              ? {
                  ...q,
                  progress: {
                    ...q.progress,
                    status: "error",
                    error: msg,
                  },
                }
              : q,
          ),
        );
      }
    }
  }, [chooseOutputFolder]);

  const cancelJob = useCallback(async (id: string) => {
    setQueue((prev) =>
      prev.map((item) =>
        item.id === id
          ? {
              ...item,
              progress: {
                ...item.progress,
                status: "cancelled",
                etaSec: null,
              },
            }
          : item,
      ),
    );
    setStatusMessage("Upscale cancelled.");
    if (!isTauriRuntime()) return;
    try {
      await invoke("cancel_job", { id });
    } catch {
      // Ignore if job already exited
    }
  }, []);

  const removeItem = useCallback(
    async (id: string) => {
      const target = queueRef.current.find((item) => item.id === id);
      if (target?.progress.status === "running") {
        await cancelJob(id);
      }
      setQueue((prev) => {
        const next = prev.filter((item) => item.id !== id);
        if (selectedId === id) {
          setSelectedId(next[0]?.id ?? null);
        }
        return next;
      });
    },
    [cancelJob, selectedId],
  );

  const revealOutput = useCallback(async (outputPath: string) => {
    if (!isTauriRuntime()) return;
    try {
      await invoke("reveal_in_folder", { path: outputPath });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setStatusMessage(`Unable to open folder: ${msg}`);
    }
  }, []);

  return {
    capabilities,
    capabilitiesLoading,
    queue,
    selectedId,
    selectedItem,
    preview,
    previewLoading,
    previewError,
    timestampSec,
    setTimestampSec,
    isDraggingOver,
    statusMessage,
    outputFolder,
    chooseOutputFolder,
    addFiles,
    openFileDialog,
    selectItem,
    updateItemSettings,
    startAll,
    cancelJob,
    removeItem,
    revealOutput,
  };
}
