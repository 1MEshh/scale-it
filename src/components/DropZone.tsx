import { FolderPlus } from "lucide-react";

interface DropZoneProps {
  isDraggingOver: boolean;
  onBrowse: () => void;
}

export function DropZone({ isDraggingOver, onBrowse }: DropZoneProps) {
  const cornerColor = isDraggingOver ? "border-[#E5A032]" : "border-[#323844]";

  return (
    <section
      aria-label="Video drop zone"
      className="relative flex flex-1 min-h-0 items-center justify-center bg-[#0B0C0E] p-8 select-none"
    >
      <div
        className={`relative flex w-full max-w-xl flex-col items-center justify-center px-8 py-16 transition-colors duration-150 ${
          isDraggingOver ? "bg-[#121417]" : "bg-transparent"
        }`}
      >
        {/* Cinema corner registration marks */}
        <span
          aria-hidden="true"
          className={`pointer-events-none absolute top-0 left-0 h-5 w-5 border-t border-l transition-colors duration-150 ${cornerColor}`}
        />
        <span
          aria-hidden="true"
          className={`pointer-events-none absolute top-0 right-0 h-5 w-5 border-t border-r transition-colors duration-150 ${cornerColor}`}
        />
        <span
          aria-hidden="true"
          className={`pointer-events-none absolute bottom-0 left-0 h-5 w-5 border-b border-l transition-colors duration-150 ${cornerColor}`}
        />
        <span
          aria-hidden="true"
          className={`pointer-events-none absolute bottom-0 right-0 h-5 w-5 border-b border-r transition-colors duration-150 ${cornerColor}`}
        />

        {/* Minimalist inline SVG mark */}
        <svg
          width="44"
          height="44"
          viewBox="0 0 44 44"
          fill="none"
          aria-hidden="true"
          className="mb-6"
        >
          <rect
            x="4"
            y="8"
            width="36"
            height="28"
            rx="2"
            stroke="#323844"
            strokeWidth="1.5"
          />
          <rect
            x="9"
            y="19"
            width="14"
            height="11"
            rx="1"
            stroke="#A0A7B4"
            strokeWidth="1.5"
          />
          <path
            d="M27 17L33 13M33 13H28.5M33 13V17.5"
            stroke="#E5A032"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>

        <h1 className="text-lg font-medium tracking-tight text-[#F5F6F8]">
          Drop video to scale
        </h1>
        <p className="mt-2 text-xs text-[#A0A7B4]">
          Drag and drop one or more clips, or browse from disk.
        </p>

        <button
          type="button"
          onClick={onBrowse}
          className="mt-6 inline-flex items-center gap-2 rounded border border-[#23272F] bg-[#121417] px-4 py-2 text-sm font-medium text-[#F5F6F8] transition-colors hover:border-[#323844] hover:bg-[#191C21] active:bg-[#121417]"
        >
          <FolderPlus className="h-4 w-4 text-[#E5A032]" aria-hidden="true" />
          Choose Video
        </button>

        <p className="mt-6 font-mono text-[11px] tracking-wider text-[#737B8A] uppercase">
          MP4, MKV, MOV, WebM, AVI
        </p>
      </div>
    </section>
  );
}
