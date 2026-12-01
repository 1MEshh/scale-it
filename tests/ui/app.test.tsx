import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../../src/App";
import { InspectorPanel } from "../../src/components/InspectorPanel";
import { StatusBar } from "../../src/components/StatusBar";
import type { QueueItem } from "../../src/hooks/useUpscaler";
import type { SystemCapabilities } from "../../src/types/ipc";

const EMOJI_PATTERN = /[\p{Emoji_Presentation}\p{Extended_Pictographic}]/u;

afterEach(() => {
  cleanup();
});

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

function createMockQueueItem(): QueueItem {
  return {
    id: "item-1",
    media: {
      path: "/media/sample_960p.mp4",
      fileName: "sample_960p.mp4",
      width: 1706,
      height: 960,
      displayAspectRatio: "16:9",
      fps: 24,
      durationSec: 7,
      fileSizeBytes: 2_500_000,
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
      subtitleStreams: 0,
      mp4Compatible: true,
    },
    target: "4k",
    preset: "cinema",
    quality: "high",
    container: "mkv",
    encoder: "hevc_nvenc",
    gpuId: 0,
    outputPath: "/media/sample_960p_4k.mkv",
    progress: {
      id: "item-1",
      percent: 0,
      fps: 0,
      etaSec: null,
      status: "queued",
    },
  };
}

describe("App (outside Tauri runtime)", () => {
  it("renders the initial DropZone cleanly with accessible controls", () => {
    render(<App />);

    const dropZone = screen.getByRole("region", { name: /video drop zone/i });
    expect(dropZone).toBeVisible();

    const heading = screen.getByRole("heading", { name: /drop video to scale/i });
    expect(heading).toBeVisible();

    const chooseButton = screen.getByRole("button", { name: /choose video/i });
    expect(chooseButton).toBeVisible();
    expect(chooseButton).toBeEnabled();

    expect(screen.getByText(/mp4, mkv, mov, webm, avi/i)).toBeVisible();
    expect(screen.getByRole("contentinfo", { name: /hardware pipeline status/i })).toBeVisible();
  });

  it("renders zero emoji characters in UI text", () => {
    const { container } = render(<App />);
    const renderedText = container.textContent ?? "";

    expect(renderedText.trim().length).toBeGreaterThan(0);
    expect(EMOJI_PATTERN.test(renderedText)).toBe(false);
  });
});

describe("InspectorPanel v1.2.0 presets", () => {
  it("renders all five v1.2.0 presets cleanly with zero emoji and updates preset selection", () => {
    const item = createMockQueueItem();
    const onUpdate = vi.fn();

    const { container } = render(
      <InspectorPanel
        item={item}
        queue={[item]}
        capabilities={MOCK_CAPABILITIES}
        statusMessage="Ready"
        onUpdate={onUpdate}
        onStartAll={vi.fn()}
        onCancel={vi.fn()}
      />,
    );

    const cinema = screen.getByRole("radio", { name: /cinema 4k/i });
    const anime = screen.getByRole("radio", { name: /anime 4k/i });
    const gaming = screen.getByRole("radio", { name: /gaming 4k/i });
    const express = screen.getByRole("radio", { name: /express 4k/i });
    const deepAi = screen.getByRole("radio", { name: /deep ai \(slow\)/i });

    expect(cinema).toBeVisible();
    expect(cinema).toHaveAttribute("aria-checked", "true");
    expect(anime).toBeVisible();
    expect(anime).toHaveAttribute("aria-checked", "false");
    expect(gaming).toBeVisible();
    expect(express).toBeVisible();
    expect(deepAi).toBeVisible();

    fireEvent.click(anime);
    expect(onUpdate).toHaveBeenCalledWith("item-1", { preset: "anime" });

    fireEvent.click(gaming);
    expect(onUpdate).toHaveBeenCalledWith("item-1", { preset: "gaming" });

    fireEvent.click(express);
    expect(onUpdate).toHaveBeenCalledWith("item-1", { preset: "fast" });

    fireEvent.click(deepAi);
    expect(onUpdate).toHaveBeenCalledWith("item-1", { preset: "deep_ai" });

    const renderedText = container.textContent ?? "";
    expect(renderedText.trim().length).toBeGreaterThan(0);
    expect(EMOJI_PATTERN.test(renderedText)).toBe(false);
  });

  it("renders Export Folder picker and Show Exported Video CTA when done", () => {
    const item = createMockQueueItem();
    item.progress.status = "done";
    item.outputPath = "/exports/sample_960p_4k (1).mkv";
    const onChooseOutputFolder = vi.fn();
    const onRevealOutput = vi.fn();

    render(
      <InspectorPanel
        item={item}
        queue={[item]}
        capabilities={MOCK_CAPABILITIES}
        statusMessage="Upscale completed"
        outputFolder="/exports"
        onChooseOutputFolder={onChooseOutputFolder}
        onRevealOutput={onRevealOutput}
        onUpdate={vi.fn()}
        onStartAll={vi.fn()}
        onCancel={vi.fn()}
      />,
    );

    const changeFolderBtn = screen.getByRole("button", { name: /change/i });
    expect(changeFolderBtn).toBeVisible();
    fireEvent.click(changeFolderBtn);
    expect(onChooseOutputFolder).toHaveBeenCalledTimes(1);

    const showVideoBtn = screen.getByRole("button", { name: /show exported video/i });
    expect(showVideoBtn).toBeVisible();
    fireEvent.click(showVideoBtn);
    expect(onRevealOutput).toHaveBeenCalledWith("/exports/sample_960p_4k (1).mkv");
  });
});

describe("StatusBar AI readiness", () => {
  it("displays AI Engine Ready and zero emoji when Real-ESRGAN is available", () => {
    const { container } = render(<StatusBar capabilities={MOCK_CAPABILITIES} loading={false} />);
    const footer = within(screen.getByRole("contentinfo", { name: /hardware pipeline status/i }));

    expect(footer.getByText("NVIDIA GeForce RTX 3060")).toBeVisible();
    expect(footer.getByText("AI Engine Ready")).toBeVisible();
    expect(footer.getByText("libplacebo")).toBeVisible();
    expect(footer.getByText("Ready")).toBeVisible();
    expect(EMOJI_PATTERN.test(container.textContent ?? "")).toBe(false);
  });
});
