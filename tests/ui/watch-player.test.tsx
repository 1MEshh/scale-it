import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../../src/App";
import { WatchPlayer, type WatchPlayerProps } from "../../src/components/WatchPlayer";
import type { QueueItem } from "../../src/hooks/useUpscaler";
import type {
  MediaInfo,
  StreamBufferEvent,
  SystemCapabilities,
  WatchSessionInfo,
} from "../../src/types/ipc";

const { mockInvoke, mockOpen, mockListen } = vi.hoisted(() => ({
  mockInvoke: vi.fn(),
  mockOpen: vi.fn(),
  mockListen: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: mockInvoke,
  convertFileSrc: (path: string) => `asset://localhost/${encodeURIComponent(path)}`,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: mockListen,
}));

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: vi.fn().mockResolvedValue(() => {}),
  }),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: mockOpen,
}));

vi.mock("hls.js", () => {
  class MockHls {
    static isSupported = vi.fn(() => true);
    static Events = {
      MANIFEST_PARSED: "hlsManifestParsed",
      FRAG_BUFFERED: "hlsFragBuffered",
      ERROR: "hlsError",
    };
    static ErrorTypes = {
      NETWORK_ERROR: "networkError",
      MEDIA_ERROR: "mediaError",
    };

    subtitleDisplay = true;
    private handlers = new Map<string, Array<(...args: unknown[]) => void>>();

    on(event: string, cb: (...args: unknown[]) => void) {
      const list = this.handlers.get(event) ?? [];
      list.push(cb);
      this.handlers.set(event, list);
    }

    loadSource = vi.fn();
    attachMedia = vi.fn();
    startLoad = vi.fn();
    recoverMediaError = vi.fn();
    destroy = vi.fn();
  }

  return { default: MockHls };
});

const EMOJI_PATTERN = /[\p{Emoji_Presentation}\p{Extended_Pictographic}]/u;

const MOCK_CAPABILITIES: SystemCapabilities = {
  ffmpegPath: "ffmpeg",
  ffprobePath: "ffprobe",
  hasLibplacebo: true,
  hasRealesrgan: true,
  realesrganPath: "realesrgan-ncnn-vulkan",
  gpus: [
    {
      id: 0,
      name: "NVIDIA GeForce RTX 3060",
      vendor: "nvidia",
      discrete: true,
    },
  ],
  selectedGpuId: 0,
  supportedEncoders: ["hevc_nvenc", "h264_nvenc", "libx265"],
  selectedTier: 1,
};

function createMockMedia(overrides: Partial<MediaInfo> = {}): MediaInfo {
  return {
    path: "/media/movie_1080p.mkv",
    fileName: "movie_1080p.mkv",
    width: 1920,
    height: 1080,
    displayAspectRatio: "16:9",
    fps: 24,
    durationSec: 125,
    fileSizeBytes: 500_000_000,
    codec: "h264",
    pixFmt: "yuv420p",
    bitDepth: 8,
    colorSpace: "bt709",
    colorPrimaries: "bt709",
    colorTransfer: "bt709",
    isHdr10: false,
    isDolbyVision: false,
    isInterlaced: false,
    audioStreams: 1,
    subtitleStreams: 1,
    mp4Compatible: false,
    ...overrides,
  };
}

function createMockQueueItem(overrides: Partial<QueueItem> = {}): QueueItem {
  const media = createMockMedia(overrides.media);
  return {
    id: "watch-item-1",
    media,
    target: "4k",
    preset: "anime",
    quality: "high",
    container: "mkv",
    encoder: "hevc_nvenc",
    gpuId: 0,
    outputPath: "/media/movie_1080p_4k.mkv",
    progress: {
      id: "watch-item-1",
      percent: 0,
      fps: 0,
      etaSec: null,
      status: "queued",
    },
    ...overrides,
  };
}

function createMockSession(overrides: Partial<WatchSessionInfo> = {}): WatchSessionInfo {
  return {
    sessionId: "sess-1",
    playlistUrl: "http://127.0.0.1:45123/stream/tok/index.m3u8",
    subtitlesUrl: "http://127.0.0.1:45123/stream/tok/subs.vtt",
    durationSec: 125,
    targetWidth: 3840,
    targetHeight: 2160,
    ...overrides,
  };
}

function renderWatchPlayer(overrides: Partial<WatchPlayerProps> = {}) {
  const item = overrides.item ?? createMockQueueItem();
  const session =
    "session" in overrides ? overrides.session : createMockSession({ durationSec: item.media.durationSec });

  const props: WatchPlayerProps = {
    item,
    session: session ?? null,
    bufferEvent: {
      sessionId: session?.sessionId ?? "sess-1",
      bufferedUntilSec: 45,
      bufferedAheadSec: 45,
      fps: 72,
      state: "ready",
    },
    bufferTargetSec: 300,
    loading: false,
    error: null,
    onStartWatch: vi.fn(),
    onSeek: vi.fn(),
    onReportProgress: vi.fn(),
    onChangeBufferTarget: vi.fn(),
    onStopWatch: vi.fn(),
    ...overrides,
  };

  return {
    props,
    ...render(<WatchPlayer {...props} />),
  };
}

beforeEach(() => {
  mockInvoke.mockReset();
  mockOpen.mockReset();
  mockListen.mockReset();
  mockListen.mockResolvedValue(() => {});

  vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(() => Promise.resolve());
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
});

afterEach(() => {
  cleanup();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  vi.restoreAllMocks();
});

describe("App workspace mode tabs (Compare & Export / Watch Live)", () => {
  it("switches between Compare & Export and Watch Live tabs via click and arrow keys", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};

    const media = createMockMedia({ durationSec: 3661 });
    const session = createMockSession({ durationSec: 3661 });

    mockOpen.mockResolvedValue(["/media/movie_1080p.mkv"]);
    mockInvoke.mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case "detect_capabilities":
          return MOCK_CAPABILITIES;
        case "probe_media":
          return media;
        case "generate_preview":
          return {
            originalPath: "/tmp/orig.png",
            upscaledPath: "/tmp/up.png",
            renderMs: 42,
          };
        case "start_watch_stream":
          return session;
        case "stop_watch_stream":
          return null;
        default:
          return null;
      }
    });

    const { container } = render(<App />);

    const chooseBtn = screen.getByRole("button", { name: /choose video/i });
    fireEvent.click(chooseBtn);

    const compareTab = await screen.findByRole("tab", { name: /compare & export/i });
    const watchTab = screen.getByRole("tab", { name: /watch live/i });

    expect(compareTab).toHaveAttribute("aria-selected", "true");
    expect(watchTab).toHaveAttribute("aria-selected", "false");

    const tablist = screen.getByRole("tablist", { name: /workspace mode/i });
    expect(tablist).toBeVisible();

    fireEvent.click(watchTab);

    await waitFor(() => {
      expect(watchTab).toHaveAttribute("aria-selected", "true");
      expect(compareTab).toHaveAttribute("aria-selected", "false");
      expect(screen.getByRole("region", { name: /4k live watch player/i })).toBeVisible();
    });

    expect(mockInvoke).toHaveBeenCalledWith("start_watch_stream", expect.any(Object));
    expect(screen.getByText(/\/ 1:01:01/)).toBeVisible();

    // Keyboard ArrowLeft on tablist switches back to Compare & Export
    fireEvent.keyDown(tablist, { key: "ArrowLeft" });

    await waitFor(() => {
      expect(compareTab).toHaveAttribute("aria-selected", "true");
      expect(watchTab).toHaveAttribute("aria-selected", "false");
    });

    expect(mockInvoke).toHaveBeenCalledWith("stop_watch_stream", { sessionId: "sess-1" });
    expect(EMOJI_PATTERN.test(container.textContent ?? "")).toBe(false);
  });
});

describe("WatchPlayer controls, seekbar, subtitles, and keyboard shortcuts", () => {
  it("renders dual-track seekbar, non-zero duration formatting, and buffer target toggles", () => {
    const onChangeBufferTarget = vi.fn();
    const onSeek = vi.fn();

    const { container } = renderWatchPlayer({
      item: createMockQueueItem({ media: createMockMedia({ durationSec: 1000 }) }),
      session: createMockSession({ durationSec: 1000 }),
      sessionStartSec: 100,
      bufferEvent: {
        sessionId: "sess-1",
        bufferedUntilSec: 350,
        bufferedAheadSec: 250,
        fps: 84.4,
        state: "ready",
      },
      bufferTargetSec: 300,
      onChangeBufferTarget,
      onSeek,
    });

    const slider = screen.getByRole("slider", { name: /playback timeline/i });
    expect(slider).toBeVisible();
    expect(slider).toHaveAttribute("aria-valuemin", "0");
    expect(slider).toHaveAttribute("aria-valuemax", "1000");
    expect(slider).toHaveAttribute("aria-valuenow", "100");
    expect(slider).toHaveAttribute("aria-valuetext", "01:40 of 16:40");

    // Verify dual-track bars (silver buffered range + amber played progress)
    const bufferedBar = slider.querySelector(".bg-\\[\\#A0A7B4\\]\\/60") as HTMLElement | null;
    const playedBar = slider.querySelector(".bg-\\[\\#E5A032\\]") as HTMLElement | null;
    expect(bufferedBar).not.toBeNull();
    expect(bufferedBar?.style.left).toBe("10%");
    expect(bufferedBar?.style.width).toBe("25%");
    expect(playedBar).not.toBeNull();
    expect(playedBar?.style.width).toBe("10%");

    expect(screen.getByText(/01:40/)).toBeVisible();
    expect(screen.getByText(/\/ 16:40/)).toBeVisible();
    expect(screen.getByText(/buffered \+4m 10s ahead/i)).toBeVisible();
    expect(screen.getByText(/84 fps/i)).toBeVisible();

    const bufferGroup = screen.getByRole("group", { name: /buffer ahead target/i });
    const btn5m = within(bufferGroup).getByRole("button", { name: "5m" });
    const btn10m = within(bufferGroup).getByRole("button", { name: "10m" });

    expect(btn5m).toHaveAttribute("aria-pressed", "true");
    expect(btn10m).toHaveAttribute("aria-pressed", "false");

    fireEvent.click(btn10m);
    expect(onChangeBufferTarget).toHaveBeenCalledWith(600);

    fireEvent.click(btn5m);
    expect(onChangeBufferTarget).toHaveBeenCalledWith(300);

    // Seeking past buffered range via End key calls onSeek with totalDuration
    fireEvent.keyDown(slider, { key: "End" });
    expect(onSeek).toHaveBeenCalledWith(1000);

    expect(EMOJI_PATTERN.test(container.textContent ?? "")).toBe(false);
  });

  it("enables CC toggle when hasSubtitles is true and disables it when false", () => {
    const { rerender } = renderWatchPlayer({
      session: createMockSession({ subtitlesUrl: "http://127.0.0.1:45123/stream/tok/subs.vtt" }),
    });

    const ccEnabled = screen.getByRole("button", { name: /hide subtitles \(c\)/i });
    expect(ccEnabled).toBeEnabled();
    expect(ccEnabled).toHaveAttribute("aria-pressed", "true");

    fireEvent.click(ccEnabled);
    const ccShow = screen.getByRole("button", { name: /show subtitles \(c\)/i });
    expect(ccShow).toHaveAttribute("aria-pressed", "false");

    const baseItem = createMockQueueItem();
    rerender(
      <WatchPlayer
        item={baseItem}
        session={createMockSession({ subtitlesUrl: null })}
        bufferEvent={null}
        bufferTargetSec={300}
        loading={false}
        error={null}
        onStartWatch={vi.fn()}
        onSeek={vi.fn()}
        onReportProgress={vi.fn()}
        onChangeBufferTarget={vi.fn()}
        onStopWatch={vi.fn()}
      />,
    );

    const ccUnavailable = screen.getByRole("button", { name: /no subtitles available/i });
    expect(ccUnavailable).toBeDisabled();
    expect(ccUnavailable).toHaveAttribute("aria-pressed", "false");
  });

  it("handles keyboard shortcuts for Space play/pause, F fullscreen, and C subtitles", async () => {
    const origRequestFullscreen = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "requestFullscreen",
    );
    const origExitFullscreen = Object.getOwnPropertyDescriptor(document, "exitFullscreen");
    const origFullscreenElement = Object.getOwnPropertyDescriptor(document, "fullscreenElement");

    const requestFullscreenMock = vi.fn().mockResolvedValue(undefined);
    const exitFullscreenMock = vi.fn().mockResolvedValue(undefined);
    let fullscreenEl: Element | null = null;

    Object.defineProperty(HTMLElement.prototype, "requestFullscreen", {
      configurable: true,
      value: function (this: Element) {
        fullscreenEl = this;
        return requestFullscreenMock();
      },
    });
    Object.defineProperty(document, "exitFullscreen", {
      configurable: true,
      value: () => {
        fullscreenEl = null;
        return exitFullscreenMock();
      },
    });
    Object.defineProperty(document, "fullscreenElement", {
      configurable: true,
      get: () => fullscreenEl,
    });

    try {
      const { container } = renderWatchPlayer();
      const playerRegion = screen.getByRole("region", { name: /4k live watch player/i });
      const video = container.querySelector("video") as HTMLVideoElement;
      expect(video).not.toBeNull();

      let pausedState = true;
      Object.defineProperty(video, "paused", {
        configurable: true,
        get: () => pausedState,
      });

      const playSpy = vi.spyOn(video, "play").mockImplementation(() => {
        pausedState = false;
        fireEvent(video, new Event("playing"));
        return Promise.resolve();
      });
      const pauseSpy = vi.spyOn(video, "pause").mockImplementation(() => {
        pausedState = true;
        fireEvent(video, new Event("pause"));
      });

      // Space starts playback when paused
      fireEvent.keyDown(playerRegion, { key: " ", code: "Space" });
      expect(playSpy).toHaveBeenCalledTimes(1);
      expect(screen.getByRole("button", { name: /pause \(space\)/i })).toBeVisible();

      // Space pauses playback when playing
      fireEvent.keyDown(playerRegion, { key: " ", code: "Space" });
      expect(pauseSpy).toHaveBeenCalledTimes(1);
      expect(screen.getByRole("button", { name: /play \(space\)/i })).toBeVisible();

      // C toggles subtitles
      const ccBtn = screen.getByRole("button", { name: /hide subtitles \(c\)/i });
      expect(ccBtn).toHaveAttribute("aria-pressed", "true");
      fireEvent.keyDown(playerRegion, { key: "c" });
      expect(screen.getByRole("button", { name: /show subtitles \(c\)/i })).toHaveAttribute(
        "aria-pressed",
        "false",
      );
      fireEvent.keyDown(playerRegion, { key: "C" });
      expect(screen.getByRole("button", { name: /hide subtitles \(c\)/i })).toHaveAttribute(
        "aria-pressed",
        "true",
      );

      // F enters and exits fullscreen
      fireEvent.keyDown(playerRegion, { key: "f" });
      await waitFor(() => {
        expect(requestFullscreenMock).toHaveBeenCalledTimes(1);
      });
      fireEvent(document, new Event("fullscreenchange"));
      expect(screen.getByRole("button", { name: /exit fullscreen \(f\)/i })).toBeVisible();

      fireEvent.keyDown(playerRegion, { key: "F" });
      await waitFor(() => {
        expect(exitFullscreenMock).toHaveBeenCalledTimes(1);
      });
      fireEvent(document, new Event("fullscreenchange"));
      expect(screen.getByRole("button", { name: /enter fullscreen \(f\)/i })).toBeVisible();
    } finally {
      if (origRequestFullscreen) {
        Object.defineProperty(HTMLElement.prototype, "requestFullscreen", origRequestFullscreen);
      } else {
        delete (HTMLElement.prototype as unknown as Record<string, unknown>).requestFullscreen;
      }
      if (origExitFullscreen) {
        Object.defineProperty(document, "exitFullscreen", origExitFullscreen);
      } else {
        delete (document as unknown as Record<string, unknown>).exitFullscreen;
      }
      if (origFullscreenElement) {
        Object.defineProperty(document, "fullscreenElement", origFullscreenElement);
      } else {
        delete (document as unknown as Record<string, unknown>).fullscreenElement;
      }
    }
  });

  it("handles forward/back seek inside buffered range without restarting stream", () => {
    const onSeek = vi.fn();
    const onReportProgress = vi.fn();
    const bufferEvent: StreamBufferEvent = {
      sessionId: "sess-1",
      bufferedUntilSec: 60,
      bufferedAheadSec: 60,
      fps: 75,
      state: "ready",
    };

    const { container } = renderWatchPlayer({
      bufferEvent,
      onSeek,
      onReportProgress,
    });

    const video = container.querySelector("video") as HTMLVideoElement;
    const fwdBtn = screen.getByRole("button", { name: /seek forward 10 seconds/i });
    fireEvent.click(fwdBtn);

    expect(onSeek).not.toHaveBeenCalled();
    expect(video.currentTime).toBe(10);
    expect(onReportProgress).toHaveBeenCalledWith(10);

    // Seeking past buffered range (>60s) invokes backend seek
    const slider = screen.getByRole("slider", { name: /playback timeline/i });
    fireEvent.keyDown(slider, { key: "End" });
    expect(onSeek).toHaveBeenCalledWith(125);
  });
});
