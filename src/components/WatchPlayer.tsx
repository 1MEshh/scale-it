import { useCallback, useEffect, useRef, useState } from "react";
import Hls from "hls.js";
import {
  AlertCircle,
  Captions,
  Loader2,
  Maximize,
  Minimize,
  Pause,
  Play,
  RefreshCw,
  RotateCcw,
  RotateCw,
  Square,
  Volume2,
  VolumeX,
} from "lucide-react";
import type { QueueItem } from "../hooks/useUpscaler";
import type { StreamBufferEvent, WatchSessionInfo } from "../types/ipc";
import { formatBufferAhead, formatPlaybackClock, TARGET_LABELS } from "../utils/format";

export interface WatchPlayerProps {
  item: QueueItem;
  session: WatchSessionInfo | null;
  bufferEvent: StreamBufferEvent | null;
  bufferTargetSec: 300 | 600;
  loading: boolean;
  error: string | null;
  onStartWatch: () => void;
  onSeek: (targetSec: number) => void;
  onReportProgress: (playbackSec: number) => void;
  onChangeBufferTarget: (sec: 300 | 600) => void;
  onStopWatch: () => void;
  sessionStartSec?: number;
}

const PROGRESS_REPORT_INTERVAL_MS = 1000;
const MAX_NETWORK_RETRIES = 6;
const MAX_MEDIA_RETRIES = 3;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function syncTextTracks(video: HTMLVideoElement | null, enabled: boolean): void {
  if (!video || !video.textTracks) return;
  for (let i = 0; i < video.textTracks.length; i += 1) {
    const track = video.textTracks[i];
    if (track.kind === "subtitles" || track.kind === "captions") {
      track.mode = enabled ? "showing" : "hidden";
    }
  }
}

export function WatchPlayer({
  item,
  session,
  bufferEvent,
  bufferTargetSec,
  loading,
  error,
  onStartWatch,
  onSeek,
  onReportProgress,
  onChangeBufferTarget,
  onStopWatch,
  sessionStartSec,
}: WatchPlayerProps) {
  const containerRef = useRef<HTMLElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const hlsRef = useRef<Hls | null>(null);
  const scrubTrackRef = useRef<HTMLDivElement | null>(null);

  const isAbsolutePtsRef = useRef<boolean>(false);
  const lastReportAtRef = useRef<number>(0);
  const skipNextClickRef = useRef<boolean>(false);
  const isDraggingScrubRef = useRef<boolean>(false);

  const [internalStartSec, setInternalStartSec] = useState<number>(0);
  const [currentTimeSec, setCurrentTimeSec] = useState<number>(0);
  const [scrubPreviewSec, setScrubPreviewSec] = useState<number | null>(null);
  const [hoverTimeSec, setHoverTimeSec] = useState<number | null>(null);
  const [hoverPercent, setHoverPercent] = useState<number>(0);

  const [isPlaying, setIsPlaying] = useState<boolean>(false);
  const [isMuted, setIsMuted] = useState<boolean>(false);
  const [volume, setVolume] = useState<number>(1);
  const [subtitlesEnabled, setSubtitlesEnabled] = useState<boolean>(true);
  const [isFullscreen, setIsFullscreen] = useState<boolean>(false);

  const [initialReady, setInitialReady] = useState<boolean>(false);
  const [isStalled, setIsStalled] = useState<boolean>(false);
  const [playbackError, setPlaybackError] = useState<string | null>(null);

  const effectiveStartSec = sessionStartSec ?? internalStartSec;
  const totalDuration = Math.max(session?.durationSec ?? item.media.durationSec, 0.1);

  const matchingBufferEvent =
    bufferEvent && (!session || bufferEvent.sessionId === session.sessionId) ? bufferEvent : null;

  const bufferedStart = clamp(effectiveStartSec, 0, totalDuration);
  const bufferedUntil = clamp(
    matchingBufferEvent ? matchingBufferEvent.bufferedUntilSec : bufferedStart,
    bufferedStart,
    totalDuration,
  );
  const displayTimeSec = clamp(scrubPreviewSec ?? currentTimeSec, 0, totalDuration);

  const aheadSec = matchingBufferEvent
    ? matchingBufferEvent.bufferedAheadSec
    : Math.max(0, bufferedUntil - displayTimeSec);

  const streamFps = matchingBufferEvent ? Math.round(matchingBufferEvent.fps) : 0;
  const bufferState = matchingBufferEvent?.state ?? (loading ? "buffering" : null);

  const effectiveError =
    error ??
    playbackError ??
    (matchingBufferEvent?.state === "error" ? (matchingBufferEvent.error ?? "Stream error.") : null);

  const hasSubtitles = Boolean(session?.subtitlesUrl);
  const showPreparingSpinner =
    !effectiveError && (loading || (session !== null && !initialReady));

  // Reset local timeline state when switching items
  useEffect(() => {
    setInternalStartSec(0);
    setCurrentTimeSec(0);
    setScrubPreviewSec(null);
    setPlaybackError(null);
    setInitialReady(false);
    setIsStalled(false);
    setIsPlaying(false);
    isAbsolutePtsRef.current = false;
  }, [item.id]);

  // Sync current time marker immediately when start offset changes externally
  useEffect(() => {
    if (sessionStartSec !== undefined) {
      setInternalStartSec(sessionStartSec);
      setCurrentTimeSec(sessionStartSec);
    }
  }, [sessionStartSec]);

  // Attach Hls.js (or native Apple HLS fallback) whenever session changes
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !session) {
      if (hlsRef.current) {
        hlsRef.current.destroy();
        hlsRef.current = null;
      }
      if (video) {
        video.pause();
        video.removeAttribute("src");
        if (typeof video.load === "function") {
          video.load();
        }
      }
      setInitialReady(false);
      setIsStalled(false);
      setIsPlaying(false);
      return;
    }

    let disposed = false;
    let networkRetries = 0;
    let mediaRetries = 0;
    let retryTimer: number | null = null;

    setInitialReady(false);
    setIsStalled(false);
    setPlaybackError(null);
    isAbsolutePtsRef.current = false;

    if (Hls.isSupported()) {
      const hls = new Hls({
        enableWorker: false,
        lowLatencyMode: false,
        maxBufferLength: 30,
        backBufferLength: 30,
      });
      hlsRef.current = hls;

      hls.on(Hls.Events.MANIFEST_PARSED, () => {
        if (disposed) return;
        hls.subtitleDisplay = subtitlesEnabled;
        syncTextTracks(video, subtitlesEnabled);
        void video.play().catch(() => {
          // Autoplay may require explicit user interaction in some environments
        });
      });

      hls.on(Hls.Events.FRAG_BUFFERED, () => {
        if (disposed) return;
        if (video.buffered.length > 0) {
          const span = video.buffered.end(0) - video.buffered.start(0);
          if (span >= 1.5 || video.readyState >= 2) {
            setInitialReady(true);
            setIsStalled(false);
          }
        } else {
          setInitialReady(true);
        }
      });

      hls.on(Hls.Events.ERROR, (_event, data) => {
        if (disposed || !data.fatal) return;
        if (data.type === Hls.ErrorTypes.NETWORK_ERROR && networkRetries < MAX_NETWORK_RETRIES) {
          networkRetries += 1;
          if (retryTimer !== null) window.clearTimeout(retryTimer);
          retryTimer = window.setTimeout(() => {
            if (!disposed) {
              hls.startLoad();
            }
          }, 400);
          return;
        }
        if (data.type === Hls.ErrorTypes.MEDIA_ERROR && mediaRetries < MAX_MEDIA_RETRIES) {
          mediaRetries += 1;
          hls.recoverMediaError();
          return;
        }
        setPlaybackError(data.details ? `HLS playback error (${data.details})` : "HLS playback error");
        hls.destroy();
        if (hlsRef.current === hls) {
          hlsRef.current = null;
        }
      });

      hls.loadSource(session.playlistUrl);
      hls.attachMedia(video);

      return () => {
        disposed = true;
        if (retryTimer !== null) window.clearTimeout(retryTimer);
        hls.destroy();
        if (hlsRef.current === hls) {
          hlsRef.current = null;
        }
      };
    }

    if (
      typeof video.canPlayType === "function" &&
      video.canPlayType("application/vnd.apple.mpegurl")
    ) {
      video.src = session.playlistUrl;
      if (typeof video.load === "function") {
        video.load();
      }
      void video.play().catch(() => {
        // Ignore autoplay denial
      });
    }

    return () => {
      disposed = true;
      if (retryTimer !== null) window.clearTimeout(retryTimer);
      video.pause();
      video.removeAttribute("src");
      if (typeof video.load === "function") {
        video.load();
      }
    };
  }, [session]);

  // Keep subtitle track visibility synchronized
  useEffect(() => {
    const video = videoRef.current;
    syncTextTracks(video, subtitlesEnabled && hasSubtitles);
    if (hlsRef.current) {
      hlsRef.current.subtitleDisplay = subtitlesEnabled && hasSubtitles;
    }
  }, [subtitlesEnabled, hasSubtitles, session]);

  // Keep video volume and mute synchronized
  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    video.muted = isMuted;
    video.volume = volume;
  }, [isMuted, volume]);

  // Track browser fullscreen state
  useEffect(() => {
    const handleFsChange = () => {
      setIsFullscreen(Boolean(document.fullscreenElement));
    };
    document.addEventListener("fullscreenchange", handleFsChange);
    return () => document.removeEventListener("fullscreenchange", handleFsChange);
  }, []);

  const togglePlayPause = useCallback(() => {
    const video = videoRef.current;
    if (!video || !session) return;
    if (video.paused || video.ended) {
      void video.play().catch(() => {});
    } else {
      video.pause();
    }
  }, [session]);

  const toggleMute = useCallback(() => {
    setIsMuted((prev) => {
      const next = !prev;
      if (!next && volume === 0) {
        setVolume(0.75);
      }
      return next;
    });
  }, [volume]);

  const toggleSubtitles = useCallback(() => {
    if (!hasSubtitles) return;
    setSubtitlesEnabled((prev) => !prev);
  }, [hasSubtitles]);

  const toggleFullscreen = useCallback(async () => {
    const el = containerRef.current;
    if (!el) return;
    try {
      if (!document.fullscreenElement) {
        await el.requestFullscreen?.();
      } else {
        await document.exitFullscreen?.();
      }
    } catch {
      // Ignore fullscreen denial outside user gesture
    }
  }, []);

  const handleRestart = useCallback(() => {
    setInternalStartSec(0);
    setCurrentTimeSec(0);
    setPlaybackError(null);
    onStartWatch();
  }, [onStartWatch]);

  const seekToAbsoluteTime = useCallback(
    (rawTargetSec: number) => {
      const targetSec = clamp(rawTargetSec, 0, totalDuration);
      const hasBufferedRange = bufferedUntil > bufferedStart;
      const isInsideBuffer =
        hasBufferedRange && targetSec >= bufferedStart && targetSec <= bufferedUntil;

      if (isInsideBuffer && videoRef.current) {
        const localSec = isAbsolutePtsRef.current
          ? targetSec
          : Math.max(0, targetSec - bufferedStart);
        videoRef.current.currentTime = localSec;
        setCurrentTimeSec(targetSec);
        lastReportAtRef.current = Date.now();
        onReportProgress(targetSec);
      } else {
        setInternalStartSec(targetSec);
        setCurrentTimeSec(targetSec);
        lastReportAtRef.current = Date.now();
        onSeek(targetSec);
      }
    },
    [bufferedStart, bufferedUntil, onReportProgress, onSeek, totalDuration],
  );

  const skipBy = useCallback(
    (deltaSec: number) => {
      seekToAbsoluteTime(displayTimeSec + deltaSec);
    },
    [displayTimeSec, seekToAbsoluteTime],
  );

  // Global cinema keyboard shortcuts while WatchPlayer is active
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
      const target = e.target instanceof Element ? e.target : null;
      if (
        target instanceof HTMLInputElement ||
        target instanceof HTMLSelectElement ||
        target instanceof HTMLTextAreaElement ||
        (target instanceof HTMLElement && target.isContentEditable)
      ) {
        return;
      }

      const key = e.key.toLowerCase();
      if (e.code === "Space" || e.key === " ") {
        const role = target?.getAttribute("role");
        if (
          target instanceof HTMLButtonElement ||
          target instanceof HTMLAnchorElement ||
          role === "button" ||
          role === "radio" ||
          role === "tab"
        ) {
          return;
        }
        e.preventDefault();
        togglePlayPause();
      } else if (e.key === "ArrowLeft") {
        if (target?.closest('[role="radiogroup"]')) return;
        e.preventDefault();
        skipBy(-10);
      } else if (e.key === "ArrowRight") {
        if (target?.closest('[role="radiogroup"]')) return;
        e.preventDefault();
        skipBy(10);
      } else if (key === "m") {
        e.preventDefault();
        toggleMute();
      } else if (key === "c") {
        e.preventDefault();
        toggleSubtitles();
      } else if (key === "f") {
        e.preventDefault();
        void toggleFullscreen();
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [skipBy, toggleFullscreen, toggleMute, togglePlayPause, toggleSubtitles]);

  // Scrub bar pointer calculation
  const getTimeFromClientX = useCallback(
    (clientX: number): { sec: number; pct: number } => {
      const track = scrubTrackRef.current;
      if (!track) return { sec: 0, pct: 0 };
      const rect = track.getBoundingClientRect();
      if (rect.width <= 0) return { sec: 0, pct: 0 };
      const ratio = clamp((clientX - rect.left) / rect.width, 0, 1);
      return { sec: ratio * totalDuration, pct: ratio * 100 };
    },
    [totalDuration],
  );

  const handleScrubPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    isDraggingScrubRef.current = true;
    e.currentTarget.setPointerCapture?.(e.pointerId);
    const { sec, pct } = getTimeFromClientX(e.clientX);
    setScrubPreviewSec(sec);
    setHoverTimeSec(sec);
    setHoverPercent(pct);
  };

  const handleScrubPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const { sec, pct } = getTimeFromClientX(e.clientX);
    setHoverTimeSec(sec);
    setHoverPercent(pct);
    if (isDraggingScrubRef.current) {
      setScrubPreviewSec(sec);
    }
  };

  const handleScrubPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!isDraggingScrubRef.current) return;
    isDraggingScrubRef.current = false;
    if (e.currentTarget.hasPointerCapture?.(e.pointerId)) {
      e.currentTarget.releasePointerCapture?.(e.pointerId);
    }
    const { sec } = getTimeFromClientX(e.clientX);
    setScrubPreviewSec(null);
    skipNextClickRef.current = true;
    seekToAbsoluteTime(sec);
  };

  const handleScrubClick = (e: React.MouseEvent<HTMLDivElement>) => {
    if (skipNextClickRef.current) {
      skipNextClickRef.current = false;
      return;
    }
    const { sec } = getTimeFromClientX(e.clientX);
    seekToAbsoluteTime(sec);
  };

  const handleScrubKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "ArrowLeft") {
      e.preventDefault();
      e.stopPropagation();
      skipBy(-10);
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      e.stopPropagation();
      skipBy(10);
    } else if (e.key === "Home") {
      e.preventDefault();
      seekToAbsoluteTime(0);
    } else if (e.key === "End") {
      e.preventDefault();
      seekToAbsoluteTime(totalDuration);
    }
  };

  // Video element lifecycle handlers
  const updatePtsOffsetMode = (video: HTMLVideoElement) => {
    if (effectiveStartSec > 2 && video.buffered.length > 0) {
      const bufStart = video.buffered.start(0);
      isAbsolutePtsRef.current = bufStart >= effectiveStartSec - 2;
    } else {
      isAbsolutePtsRef.current = false;
    }
  };

  const handleVideoTimeUpdate = () => {
    const video = videoRef.current;
    if (!video) return;
    updatePtsOffsetMode(video);
    const absSec = clamp(
      isAbsolutePtsRef.current ? video.currentTime : effectiveStartSec + video.currentTime,
      0,
      totalDuration,
    );
    if (!isDraggingScrubRef.current) {
      setCurrentTimeSec(absSec);
    }
    if (video.currentTime > 0.1) {
      setInitialReady(true);
    }
    const now = Date.now();
    if (now - lastReportAtRef.current >= PROGRESS_REPORT_INTERVAL_MS) {
      lastReportAtRef.current = now;
      onReportProgress(absSec);
    }
  };

  const handleVideoProgress = () => {
    const video = videoRef.current;
    if (!video) return;
    updatePtsOffsetMode(video);
    if (video.buffered.length > 0) {
      const span = video.buffered.end(0) - video.buffered.start(0);
      if (span >= 1.5 || video.readyState >= 3) {
        setInitialReady(true);
      }
    }
  };

  const handleVideoLoadedMetadata = () => {
    const video = videoRef.current;
    if (!video) return;
    updatePtsOffsetMode(video);
    syncTextTracks(video, subtitlesEnabled && hasSubtitles);
  };

  const playedPct = clamp((displayTimeSec / totalDuration) * 100, 0, 100);
  const bufferedStartPct = clamp((bufferedStart / totalDuration) * 100, 0, 100);
  const bufferedSpanPct = clamp(
    ((bufferedUntil - bufferedStart) / totalDuration) * 100,
    0,
    100 - bufferedStartPct,
  );

  const indicatorColor =
    bufferState === "ready" || bufferState === "eof"
      ? "bg-[#34D399]"
      : bufferState === "error"
        ? "bg-[#F87171]"
        : bufferState === "buffering" || bufferState === "throttled"
          ? "bg-[#E5A032]"
          : "bg-[#737B8A]";

  const stateSuffix =
    bufferState === "throttled"
      ? "Buffer full"
      : bufferState === "eof"
        ? "Complete"
        : bufferState === "buffering"
          ? "Buffering"
          : bufferState === "ready"
            ? "Ready"
            : null;

  const hoverInsideBuffer =
    hoverTimeSec !== null &&
    bufferedUntil > bufferedStart &&
    hoverTimeSec >= bufferedStart &&
    hoverTimeSec <= bufferedUntil;

  return (
    <section
      ref={containerRef}
      aria-label="4K live watch player"
      className="relative flex flex-1 min-h-0 flex-col bg-[#0B0C0E] select-none"
    >
      {/* Video Viewport */}
      <div className="relative flex flex-1 min-h-0 items-center justify-center overflow-hidden bg-[#0B0C0E]">
        {/* Top Live Telemetry HUD */}
        <div className="pointer-events-none absolute top-3 right-3 left-3 z-20 flex flex-wrap items-center justify-between gap-2">
          <div
            role="status"
            aria-live="polite"
            className="pointer-events-auto inline-flex items-center gap-2 rounded border border-[#23272F] bg-[#0B0C0E]/85 px-2.5 py-1 font-mono text-[11px] tabular-nums text-[#F5F6F8] backdrop-blur-xs"
          >
            <span
              aria-hidden="true"
              className={`h-2 w-2 shrink-0 rounded-full ${indicatorColor} ${
                bufferState === "buffering" ? "animate-pulse" : ""
              }`}
            />
            <span>
              Buffered {formatBufferAhead(aheadSec)} ahead · {TARGET_LABELS[item.target]} ·{" "}
              {streamFps} fps
            </span>
            {stateSuffix && (
              <span className="border-l border-[#23272F] pl-2 text-[10px] tracking-wider text-[#A0A7B4] uppercase">
                {stateSuffix}
              </span>
            )}
          </div>

          <div
            role="group"
            aria-label="Buffer ahead target"
            className="pointer-events-auto inline-flex items-center gap-1 rounded border border-[#23272F] bg-[#0B0C0E]/85 p-0.5 font-mono text-[11px] tabular-nums backdrop-blur-xs"
          >
            <span className="px-1.5 text-[10px] tracking-wider text-[#A0A7B4] uppercase">
              Buffer
            </span>
            <button
              type="button"
              aria-pressed={bufferTargetSec === 300}
              onClick={() => onChangeBufferTarget(300)}
              className={`rounded-xs px-2 py-0.5 transition-colors ${
                bufferTargetSec === 300
                  ? "bg-[#E5A032] font-semibold text-[#0B0C0E]"
                  : "text-[#A0A7B4] hover:bg-[#191C21] hover:text-[#F5F6F8]"
              }`}
            >
              5m
            </button>
            <button
              type="button"
              aria-pressed={bufferTargetSec === 600}
              onClick={() => onChangeBufferTarget(600)}
              className={`rounded-xs px-2 py-0.5 transition-colors ${
                bufferTargetSec === 600
                  ? "bg-[#E5A032] font-semibold text-[#0B0C0E]"
                  : "text-[#A0A7B4] hover:bg-[#191C21] hover:text-[#F5F6F8]"
              }`}
            >
              10m
            </button>
          </div>
        </div>

        {/* HTML5 Video Element */}
        <video
          ref={videoRef}
          playsInline
          preload="auto"
          crossOrigin={session?.subtitlesUrl ? "anonymous" : undefined}
          onClick={togglePlayPause}
          onDoubleClick={() => void toggleFullscreen()}
          onLoadedMetadata={handleVideoLoadedMetadata}
          onCanPlay={() => {
            setInitialReady(true);
            setIsStalled(false);
          }}
          onPlaying={() => {
            setInitialReady(true);
            setIsStalled(false);
            setIsPlaying(true);
          }}
          onPause={() => setIsPlaying(false)}
          onWaiting={() => {
            if (initialReady) setIsStalled(true);
          }}
          onEnded={() => {
            setIsPlaying(false);
            setIsStalled(false);
          }}
          onProgress={handleVideoProgress}
          onTimeUpdate={handleVideoTimeUpdate}
          className="h-full w-full cursor-pointer bg-[#0B0C0E] object-contain"
        >
          {session?.subtitlesUrl && (
            <track
              key={session.subtitlesUrl}
              kind="subtitles"
              label="Subtitles"
              src={session.subtitlesUrl}
              default
            />
          )}
        </video>

        {/* Preparing / Initial 2s Segment Buffering Spinner */}
        {showPreparingSpinner && (
          <div
            role="status"
            aria-live="polite"
            className="pointer-events-none absolute inset-0 z-10 flex flex-col items-center justify-center gap-3 bg-[#0B0C0E]/75"
          >
            <Loader2 className="h-6 w-6 animate-spin text-[#E5A032]" aria-hidden="true" />
            <p className="font-mono text-xs tabular-nums text-[#F5F6F8]">
              Preparing 4K live stream...
            </p>
          </div>
        )}

        {/* Mid-Stream Stall Indicator */}
        {!showPreparingSpinner && isStalled && !effectiveError && session && (
          <div
            role="status"
            aria-live="polite"
            className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center bg-[#0B0C0E]/40"
          >
            <div className="inline-flex items-center gap-2 rounded border border-[#23272F] bg-[#121417]/90 px-3 py-1.5 font-mono text-xs text-[#F5F6F8]">
              <Loader2 className="h-4 w-4 animate-spin text-[#E5A032]" aria-hidden="true" />
              Buffering...
            </div>
          </div>
        )}

        {/* Stream Error State */}
        {effectiveError && (
          <div
            role="alert"
            className="absolute inset-0 z-10 flex flex-col items-center justify-center gap-3 bg-[#0B0C0E]/90 px-6 text-center"
          >
            <AlertCircle className="h-6 w-6 text-[#F87171]" aria-hidden="true" />
            <p className="max-w-md font-mono text-xs text-[#F87171]">{effectiveError}</p>
            <button
              type="button"
              onClick={handleRestart}
              className="inline-flex items-center gap-1.5 rounded border border-[#23272F] bg-[#121417] px-3 py-1.5 text-xs font-medium text-[#F5F6F8] transition-colors hover:border-[#323844] hover:bg-[#191C21]"
            >
              <RefreshCw className="h-3.5 w-3.5 text-[#E5A032]" aria-hidden="true" />
              Retry Stream
            </button>
          </div>
        )}

        {/* Idle / Stopped State */}
        {!session && !loading && !effectiveError && (
          <div className="absolute inset-0 z-10 flex flex-col items-center justify-center gap-3 bg-[#0B0C0E]/90 px-6 text-center">
            <p className="font-mono text-xs text-[#A0A7B4]">
              {item.media.fileName} · {TARGET_LABELS[item.target]} stream stopped
            </p>
            <button
              type="button"
              onClick={handleRestart}
              className="inline-flex items-center gap-2 rounded bg-[#E5A032] px-4 py-2 text-xs font-semibold text-[#0B0C0E] transition-colors hover:bg-[#EEB24D] active:bg-[#C8861E]"
            >
              <Play className="h-3.5 w-3.5 fill-current" aria-hidden="true" />
              Start 4K Stream
            </button>
          </div>
        )}
      </div>

      {/* Bottom Controls Dock + YouTube-Style Dual-Track Scrub Bar */}
      <div className="shrink-0 border-t border-[#23272F] bg-[#121417] px-3 pt-1.5 pb-2.5 space-y-1.5">
        {/* Dual-Track Scrub Bar */}
        <div
          ref={scrubTrackRef}
          role="slider"
          tabIndex={0}
          aria-label="Playback timeline"
          aria-valuemin={0}
          aria-valuemax={Math.round(totalDuration)}
          aria-valuenow={Math.round(displayTimeSec)}
          aria-valuetext={`${formatPlaybackClock(displayTimeSec)} of ${formatPlaybackClock(totalDuration)}`}
          onPointerDown={handleScrubPointerDown}
          onPointerMove={handleScrubPointerMove}
          onPointerUp={handleScrubPointerUp}
          onPointerCancel={handleScrubPointerUp}
          onPointerLeave={() => {
            if (!isDraggingScrubRef.current) setHoverTimeSec(null);
          }}
          onClick={handleScrubClick}
          onKeyDown={handleScrubKeyDown}
          className="group relative flex h-5 w-full cursor-pointer items-center focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#E5A032]"
        >
          {/* Hover Timestamp Tooltip */}
          {hoverTimeSec !== null && (
            <div
              aria-hidden="true"
              style={{ left: `${clamp(hoverPercent, 4, 96)}%` }}
              className="pointer-events-none absolute -top-7 -translate-x-1/2 rounded border border-[#23272F] bg-[#0B0C0E] px-2 py-0.5 font-mono text-[10px] tabular-nums whitespace-nowrap text-[#F5F6F8]"
            >
              <span>{formatPlaybackClock(hoverTimeSec)}</span>
              <span className="ml-1.5 text-[#A0A7B4]">
                {hoverInsideBuffer ? "Buffered" : "Seek"}
              </span>
            </div>
          )}

          {/* Dark Base Rail (#23272F) */}
          <div className="relative h-1.5 w-full overflow-hidden rounded-full bg-[#23272F] transition-[height] duration-100 group-hover:h-2">
            {/* Silver Buffered Range (#A0A7B4/60) from sessionStartSec to bufferedUntilSec */}
            <div
              aria-hidden="true"
              style={{
                left: `${bufferedStartPct}%`,
                width: `${bufferedSpanPct}%`,
              }}
              className="absolute inset-y-0 bg-[#A0A7B4]/60 transition-[left,width] duration-150"
            />
            {/* Amber Played Bar (#E5A032) up to currentTime */}
            <div
              aria-hidden="true"
              style={{ width: `${playedPct}%` }}
              className="absolute inset-y-0 left-0 bg-[#E5A032]"
            />
          </div>

          {/* Amber Scrub Thumb */}
          <div
            aria-hidden="true"
            style={{ left: `${playedPct}%` }}
            className="pointer-events-none absolute h-3 w-3 -translate-x-1/2 rounded-full border-2 border-[#0B0C0E] bg-[#E5A032] transition-transform duration-100 group-hover:scale-125"
          />
        </div>

        {/* Transport Controls Row */}
        <div className="flex items-center justify-between gap-3">
          <div className="flex items-center gap-1.5">
            {/* Play / Pause (Space) */}
            <button
              type="button"
              aria-label={isPlaying ? "Pause (Space)" : "Play (Space)"}
              title={isPlaying ? "Pause (Space)" : "Play (Space)"}
              disabled={!session}
              onClick={togglePlayPause}
              className="inline-flex h-7 w-7 items-center justify-center rounded border border-[#23272F] bg-[#0B0C0E] text-[#F5F6F8] transition-colors hover:border-[#323844] hover:bg-[#191C21] disabled:cursor-not-allowed disabled:opacity-40"
            >
              {isPlaying ? (
                <Pause className="h-3.5 w-3.5 fill-current" aria-hidden="true" />
              ) : (
                <Play className="h-3.5 w-3.5 fill-current text-[#E5A032]" aria-hidden="true" />
              )}
            </button>

            {/* -10s (ArrowLeft) */}
            <button
              type="button"
              aria-label="Seek back 10 seconds (Left Arrow)"
              title="Back 10s (Left Arrow)"
              onClick={() => skipBy(-10)}
              className="inline-flex h-7 items-center gap-1 rounded border border-[#23272F] bg-[#0B0C0E] px-2 font-mono text-[11px] tabular-nums text-[#A0A7B4] transition-colors hover:border-[#323844] hover:bg-[#191C21] hover:text-[#F5F6F8]"
            >
              <RotateCcw className="h-3 w-3" aria-hidden="true" />
              -10s
            </button>

            {/* +10s (ArrowRight) */}
            <button
              type="button"
              aria-label="Seek forward 10 seconds (Right Arrow)"
              title="Forward 10s (Right Arrow)"
              onClick={() => skipBy(10)}
              className="inline-flex h-7 items-center gap-1 rounded border border-[#23272F] bg-[#0B0C0E] px-2 font-mono text-[11px] tabular-nums text-[#A0A7B4] transition-colors hover:border-[#323844] hover:bg-[#191C21] hover:text-[#F5F6F8]"
            >
              +10s
              <RotateCw className="h-3 w-3" aria-hidden="true" />
            </button>

            {/* Volume / Mute (M) */}
            <div className="ml-1 flex items-center gap-1.5">
              <button
                type="button"
                aria-label={isMuted || volume === 0 ? "Unmute (M)" : "Mute (M)"}
                aria-pressed={isMuted || volume === 0}
                title={isMuted ? "Unmute (M)" : "Mute (M)"}
                onClick={toggleMute}
                className="inline-flex h-7 w-7 items-center justify-center rounded border border-[#23272F] bg-[#0B0C0E] text-[#A0A7B4] transition-colors hover:border-[#323844] hover:bg-[#191C21] hover:text-[#F5F6F8]"
              >
                {isMuted || volume === 0 ? (
                  <VolumeX className="h-3.5 w-3.5 text-[#F87171]" aria-hidden="true" />
                ) : (
                  <Volume2 className="h-3.5 w-3.5" aria-hidden="true" />
                )}
              </button>
              <input
                type="range"
                aria-label="Volume"
                min={0}
                max={1}
                step={0.05}
                value={isMuted ? 0 : volume}
                onChange={(e) => {
                  const nextVol = Number(e.target.value);
                  setVolume(nextVol);
                  if (nextVol > 0 && isMuted) {
                    setIsMuted(false);
                  }
                }}
                className="cinema-scrubber hidden w-16 sm:block"
              />
            </div>

            {/* Playback Clock */}
            <span className="ml-2 font-mono text-[11px] tabular-nums text-[#F5F6F8]">
              {formatPlaybackClock(displayTimeSec)}{" "}
              <span className="text-[#A0A7B4]">/ {formatPlaybackClock(totalDuration)}</span>
            </span>
          </div>

          <div className="flex items-center gap-1.5">
            {/* Subtitles Toggle (C) */}
            <button
              type="button"
              aria-label={
                hasSubtitles
                  ? subtitlesEnabled
                    ? "Hide subtitles (C)"
                    : "Show subtitles (C)"
                  : "No subtitles available"
              }
              aria-pressed={hasSubtitles && subtitlesEnabled}
              disabled={!hasSubtitles}
              title={hasSubtitles ? "Subtitles (C)" : "No subtitles in source"}
              onClick={toggleSubtitles}
              className={`inline-flex h-7 items-center gap-1 rounded border px-2 font-mono text-[11px] transition-colors ${
                !hasSubtitles
                  ? "cursor-not-allowed border-[#23272F] bg-[#0B0C0E] text-[#737B8A]/50"
                  : subtitlesEnabled
                    ? "border-[#E5A032]/70 bg-[#191C21] text-[#E5A032]"
                    : "border-[#23272F] bg-[#0B0C0E] text-[#A0A7B4] hover:border-[#323844] hover:text-[#F5F6F8]"
              }`}
            >
              <Captions className="h-3.5 w-3.5" aria-hidden="true" />
              CC
            </button>

            {/* Stop Stream */}
            {session && (
              <button
                type="button"
                aria-label="Stop live stream"
                title="Stop live stream"
                onClick={onStopWatch}
                className="inline-flex h-7 items-center gap-1 rounded border border-[#23272F] bg-[#0B0C0E] px-2 text-[11px] font-medium text-[#A0A7B4] transition-colors hover:border-[#323844] hover:bg-[#191C21] hover:text-[#F87171]"
              >
                <Square className="h-3 w-3 fill-current" aria-hidden="true" />
                Stop
              </button>
            )}

            {/* Restart Stream */}
            <button
              type="button"
              aria-label="Restart stream"
              title="Restart stream from beginning"
              onClick={handleRestart}
              className="inline-flex h-7 items-center gap-1 rounded border border-[#23272F] bg-[#0B0C0E] px-2 text-[11px] font-medium text-[#A0A7B4] transition-colors hover:border-[#323844] hover:bg-[#191C21] hover:text-[#F5F6F8]"
            >
              <RefreshCw className="h-3 w-3 text-[#E5A032]" aria-hidden="true" />
              Restart
            </button>

            {/* Fullscreen (F) */}
            <button
              type="button"
              aria-label={isFullscreen ? "Exit fullscreen (F)" : "Enter fullscreen (F)"}
              title={isFullscreen ? "Exit fullscreen (F)" : "Fullscreen (F)"}
              onClick={() => void toggleFullscreen()}
              className="inline-flex h-7 w-7 items-center justify-center rounded border border-[#23272F] bg-[#0B0C0E] text-[#A0A7B4] transition-colors hover:border-[#323844] hover:bg-[#191C21] hover:text-[#F5F6F8]"
            >
              {isFullscreen ? (
                <Minimize className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <Maximize className="h-3.5 w-3.5" aria-hidden="true" />
              )}
            </button>
          </div>
        </div>
      </div>
    </section>
  );
}
