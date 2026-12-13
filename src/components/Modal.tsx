import { useEffect, useRef } from "react";
import { X } from "lucide-react";

/** A glass dialog. Esc closes it; focus moves inside on open. */
export function Modal({ title, onClose, children, wide }: { title: React.ReactNode; onClose(): void; children: React.ReactNode; wide?: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector<HTMLElement>("[autofocus], input, select, textarea, button:not(.modal-x)")?.focus();
  }, []);
  return (
    <div className="backdrop" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div ref={ref} className={"modal glass" + (wide ? " wide" : "")} role="dialog" aria-modal="true" aria-label={typeof title === "string" ? title : undefined}
        onKeyDown={(e) => { if (e.key === "Escape") { e.stopPropagation(); onClose(); } e.stopPropagation(); }}>
        <div className="modal-head">
          <h2>{title}</h2>
          <button className="icon-btn ghost modal-x" aria-label="Close" title="Close" onClick={onClose}><X className="icon" /></button>
        </div>
        <div className="modal-body">{children}</div>
      </div>
    </div>
  );
}
