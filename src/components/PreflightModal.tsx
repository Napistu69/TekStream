import { CheckCircle2, AlertTriangle, XCircle } from "lucide-react";
import { Modal } from "./Modal";
import { decide } from "../lib/studio";
import type { PreflightReport } from "../lib/types";

/** The pre-flight check: every item in plain words, and whether it is safe to start. */
export function PreflightModal({ report, purpose, onStart, onClose }: { report: PreflightReport; purpose: "record" | "live" | "check"; onStart?: () => void; onClose(): void }) {
  const d = decide(report);
  const Icon = { pass: CheckCircle2, warn: AlertTriangle, fail: XCircle };
  return (
    <Modal title="Pre-flight check" onClose={onClose} wide>
      <ul className="pf-list">
        {report.items.map((i) => {
          const I = Icon[i.level];
          return <li key={i.name} className={"pf " + i.level}><I className="icon" /><b>{i.name}</b><span>{i.detail}</span></li>;
        })}
      </ul>
      <p className="hint">{d === "block" ? "Fix the red items first." : d === "confirm" ? "Ready, with warnings worth a look." : "All clear."}{report.encoder ? " Encoder: " + report.encoder + "." : ""}</p>
      <div className="row-btns">
        {purpose !== "check" && onStart ? <button className="btn" disabled={d === "block"} onClick={onStart}>{purpose === "live" ? "Go live anyway" : "Start recording anyway"}</button> : null}
        <button className="btn ghost" onClick={onClose}>Close</button>
      </div>
    </Modal>
  );
}
