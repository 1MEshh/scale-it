import type { KeyboardEvent } from "react";
import { FolderPlus, PlayCircle, SlidersHorizontal } from "lucide-react";
import { DropZone } from "./components/DropZone";
import { InspectorPanel } from "./components/InspectorPanel";
import { QueueBar } from "./components/QueueBar";
import { SplitPreview } from "./components/SplitPreview";
import { StatusBar } from "./components/StatusBar";
import { WatchPlayer } from "./components/WatchPlayer";
import { useUpscaler } from "./hooks/useUpscaler";
import { TARGET_LABELS } from "./utils/format";

export function App() {
  const {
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
    openFileDialog,
    selectItem,
    updateItemSettings,
    startAll,
    cancelJob,
    removeItem,
    revealOutput,
    viewMode,
    setViewMode,
    watchSession,
    watchStartSec,
    watchLoading,
    watchError,
    bufferEvent,
    bufferTargetSec,
    startWatchStream,
    seekWatchStream,
    reportWatchProgress,
    stopWatchStream,
    changeBufferTarget,
  } = useUpscaler();

  const handleTabKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      e.preventDefault();
      const nextMode = viewMode === "compare" ? "watch" : "compare";
      setViewMode(nextMode);
      const targetId = nextMode === "compare" ? "tab-compare" : "tab-watch";
      document.getElementById(targetId)?.focus();
    }
  };

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-[#0B0C0E] text-[#F5F6F8]">
      <div className="flex flex-1 min-h-0">
        <main className="flex flex-1 min-w-0 flex-col min-h-0">
          {selectedItem ? (
            <>
              {/* Compact Top Workspace Mode Bar */}
              <div className="flex h-10 shrink-0 items-center justify-between gap-3 border-b border-[#23272F] bg-[#121417] px-3">
                <div className="flex items-center gap-3 min-w-0">
                  <span className="shrink-0 text-xs font-semibold tracking-tight text-[#F5F6F8]">
                    Scale It
                  </span>
                  <span aria-hidden="true" className="h-4 w-px bg-[#23272F]" />
                  <div
                    role="tablist"
                    aria-label="Workspace mode"
                    onKeyDown={handleTabKeyDown}
                    className="inline-flex items-center gap-1 rounded border border-[#23272F] bg-[#0B0C0E] p-0.5"
                  >
                    <button
                      id="tab-compare"
                      type="button"
                      role="tab"
                      aria-selected={viewMode === "compare"}
                      aria-controls="workspace-tabpanel"
                      tabIndex={viewMode === "compare" ? 0 : -1}
                      onClick={() => setViewMode("compare")}
                      className={`inline-flex items-center gap-1.5 rounded-xs px-2.5 py-1 text-xs font-medium transition-colors ${
                        viewMode === "compare"
                          ? "bg-[#191C21] text-[#F5F6F8] shadow-[inset_0_-2px_0_0_#E5A032]"
                          : "text-[#A0A7B4] hover:text-[#F5F6F8]"
                      }`}
                    >
                      <SlidersHorizontal
                        className={`h-3.5 w-3.5 ${
                          viewMode === "compare" ? "text-[#E5A032]" : "text-[#A0A7B4]"
                        }`}
                        aria-hidden="true"
                      />
                      Compare &amp; Export
                    </button>

                    <button
                      id="tab-watch"
                      type="button"
                      role="tab"
                      aria-selected={viewMode === "watch"}
                      aria-controls="workspace-tabpanel"
                      tabIndex={viewMode === "watch" ? 0 : -1}
                      onClick={() => setViewMode("watch")}
                      className={`inline-flex items-center gap-1.5 rounded-xs px-2.5 py-1 text-xs font-medium transition-colors ${
                        viewMode === "watch"
                          ? "bg-[#191C21] text-[#F5F6F8] shadow-[inset_0_-2px_0_0_#E5A032]"
                          : "text-[#A0A7B4] hover:text-[#F5F6F8]"
                      }`}
                    >
                      <PlayCircle
                        className={`h-3.5 w-3.5 ${
                          viewMode === "watch" ? "text-[#E5A032]" : "text-[#A0A7B4]"
                        }`}
                        aria-hidden="true"
                      />
                      Watch Live
                    </button>
                  </div>
                </div>

                <div className="flex items-center gap-2.5 min-w-0">
                  {viewMode === "watch" ? (
                    <>
                      <button
                        type="button"
                        onClick={openFileDialog}
                        className="inline-flex shrink-0 items-center gap-1.5 rounded border border-[#23272F] bg-[#0B0C0E] px-2 py-1 text-xs font-medium text-[#A0A7B4] transition-colors hover:border-[#323844] hover:text-[#F5F6F8]"
                      >
                        <FolderPlus className="h-3.5 w-3.5 text-[#E5A032]" aria-hidden="true" />
                        Add
                      </button>
                      <span
                        className="hidden sm:inline truncate max-w-52 text-xs font-medium text-[#F5F6F8]"
                        title={selectedItem.media.fileName}
                      >
                        {selectedItem.media.fileName}
                      </span>
                      <span className="shrink-0 rounded border border-[#23272F] bg-[#0B0C0E] px-1.5 py-0.5 font-mono text-[11px] tabular-nums text-[#A0A7B4]">
                        {selectedItem.media.height}p → {TARGET_LABELS[selectedItem.target]}
                      </span>
                    </>
                  ) : (
                    <span className="font-mono text-[11px] tabular-nums text-[#A0A7B4]">
                      {queue.length} {queue.length === 1 ? "clip" : "clips"}
                    </span>
                  )}
                </div>
              </div>

              <div
                id="workspace-tabpanel"
                role="tabpanel"
                aria-labelledby={viewMode === "compare" ? "tab-compare" : "tab-watch"}
                className="flex flex-1 min-h-0 flex-col"
              >
                {viewMode === "compare" ? (
                  <SplitPreview
                    item={selectedItem}
                    preview={preview}
                    previewLoading={previewLoading}
                    previewError={previewError}
                    timestampSec={timestampSec}
                    onTimestampChange={setTimestampSec}
                    onAddMore={openFileDialog}
                  />
                ) : (
                  <WatchPlayer
                    item={selectedItem}
                    session={watchSession}
                    sessionStartSec={watchStartSec}
                    bufferEvent={bufferEvent}
                    bufferTargetSec={bufferTargetSec}
                    loading={watchLoading}
                    error={watchError}
                    onStartWatch={() => void startWatchStream(0)}
                    onSeek={(targetSec) => void seekWatchStream(targetSec)}
                    onReportProgress={(playbackSec) => void reportWatchProgress(playbackSec)}
                    onChangeBufferTarget={changeBufferTarget}
                    onStopWatch={() => void stopWatchStream()}
                  />
                )}
              </div>

              <QueueBar
                queue={queue}
                selectedId={selectedId}
                onSelect={selectItem}
                onCancel={cancelJob}
                onRemove={removeItem}
                onRevealOutput={revealOutput}
              />
            </>
          ) : (
            <DropZone isDraggingOver={isDraggingOver} onBrowse={openFileDialog} />
          )}
        </main>

        {selectedItem && (
          <InspectorPanel
            item={selectedItem}
            queue={queue}
            capabilities={capabilities}
            statusMessage={statusMessage}
            outputFolder={outputFolder}
            onChooseOutputFolder={chooseOutputFolder}
            onRevealOutput={revealOutput}
            onUpdate={updateItemSettings}
            onStartAll={startAll}
            onCancel={cancelJob}
          />
        )}
      </div>

      <StatusBar capabilities={capabilities} loading={capabilitiesLoading} />
    </div>
  );
}

export default App;
