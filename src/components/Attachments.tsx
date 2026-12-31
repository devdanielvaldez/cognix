import {
  File, FileArchive, FileAudio, FileCode2, FileImage, FileSpreadsheet, FileText, FileVideo, FileWarning, Loader2, Presentation, X, BookOpen, Braces,
} from "lucide-react";
import { DocInfo, fmtBytes } from "../api";
import { useStore } from "../store";

export type Attachment = DocInfo & { loading?: boolean };

const ICON: Record<string, any> = {
  image: FileImage, pdf: FileText, word: FileText, text: FileText, spreadsheet: FileSpreadsheet, presentation: Presentation,
  code: FileCode2, data: Braces, archive: FileArchive, audio: FileAudio, video: FileVideo, ebook: BookOpen, binary: File,
};

export function kindIcon(kind: string, error?: boolean) {
  return error ? FileWarning : ICON[kind] ?? File;
}

/** Roughly how much context an attachment costs, so users can judge it on slow machines. */
function cost(d: DocInfo) {
  if (d.kind === "image") return "vision";
  if (!d.chars) return "no text";
  const tok = Math.round(d.chars / 4);
  return tok >= 1000 ? `~${(tok / 1000).toFixed(tok >= 10_000 ? 0 : 1)}k tokens` : `~${tok} tokens`;
}

export function AttachmentChip({ a, onRemove }: { a: Attachment; onRemove?: () => void }) {
  // Mirrors digest::chunk_chars: documents bigger than this are read completely in parts.
  const numCtx = useStore((s) => s.config?.num_ctx ?? 16384);
  const chunk = Math.min(Math.max(numCtx * 2, 6000), 60000);
  const parts = a.kind !== "image" && a.chars > numCtx * 2 ? Math.ceil((a.chars * 1.05) / chunk) : 0;
  const Icon = a.loading ? Loader2 : kindIcon(a.kind, !!a.error);
  const unreadable = !a.loading && !a.error && a.kind !== "image" && !a.chars;
  return (
    <div className={`attach-chip k-${a.kind}${a.error ? " err" : ""}`} title={a.error ?? (a.preview ? a.preview : a.path)}>
      {a.kind === "image" && a.image_b64 ? (
        <img src={`data:${a.mime || "image/png"};base64,${a.image_b64}`} />
      ) : (
        <span className="attach-icon"><Icon size={16} className={a.loading ? "spin" : ""} /></span>
      )}
      <div className="attach-meta">
        <b>{a.name}</b>
        <span>{a.loading ? "Reading…" : a.error ? a.error : `${a.label} · ${fmtBytes(a.size)} · ${cost(a)}`}</span>
        {unreadable && <span className="dim">The model can see it's attached but can't read its contents.</span>}
        {parts > 1 && <span className="attach-parts">Large: read completely in ~{parts} parts</span>}
      </div>
      {onRemove && <button className="attach-x" onClick={onRemove} title="Remove"><X size={11} /></button>}
    </div>
  );
}
