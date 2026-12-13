import { AlertTriangle, CheckCircle2 } from "lucide-react";

export interface Toast { id: number; text: string; tone: "info" | "warn" | "error" }

/** Short messages in the corner; each fades after a few seconds or on click. */
export function Toasts({ items, onDismiss }: { items: Toast[]; onDismiss(id: number): void }) {
  return (
    <div className="toasts" aria-live="polite">
      {items.map((t) => (
        <div key={t.id} className={"toast glass " + t.tone} role={t.tone === "error" ? "alert" : "status"} onClick={() => onDismiss(t.id)}>
          {t.tone === "info" ? <CheckCircle2 className="icon" /> : <AlertTriangle className="icon" />}
          <span>{t.text}</span>
        </div>
      ))}
    </div>
  );
}
