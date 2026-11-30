import { DropZone } from "./components/DropZone";
import { InspectorPanel } from "./components/InspectorPanel";
import { QueueBar } from "./components/QueueBar";
import { SplitPreview } from "./components/SplitPreview";
import { StatusBar } from "./components/StatusBar";
import { useUpscaler } from "./hooks/useUpscaler";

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
  } = useUpscaler();

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-[#0B0C0E] text-[#F5F6F8]">
      <div className="flex flex-1 min-h-0">
        <main className="flex flex-1 min-w-0 flex-col min-h-0">
          {selectedItem ? (
            <>
              <SplitPreview
                item={selectedItem}
                preview={preview}
                previewLoading={previewLoading}
                previewError={previewError}
                timestampSec={timestampSec}
                onTimestampChange={setTimestampSec}
                onAddMore={openFileDialog}
              />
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
