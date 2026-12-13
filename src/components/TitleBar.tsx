import { useEffect, useState } from "react";
import type { Window as TauriWindow } from "@tauri-apps/api/window";
import { Settings as Gear, Info, FolderOpen, ShieldCheck } from "lucide-react";
import { isDesktop } from "../lib/api";
import type { Badge } from "../lib/studio";

// Window-control glyphs, drawn at a fixed 10px so they stay crisp at any text size or DPI.
const GLYPHS = {
  min: "M0.5 5.5h9",
  max: "M0.5 0.5h9v9h-9z",
  restore: "M2.5 2.5h7v7h-7zM2.5 2.5v-2h7v2M0.5 2.5v7",
  close: "M0.5 0.5l9 9M9.5 0.5l-9 9",
};
function Glyph({ d }: { d: string }) {
  return <svg className="tb-glyph" viewBox="0 0 10 10" aria-hidden="true"><path d={d} /></svg>;
}

export interface TitleActions { onPreflight(): void; onFolder(): void; onSettings(): void; onAbout(): void; onClose(): void }

/** The 34px frosted glass title bar. Empty space drags the window; double-click there maximizes. */
export function TitleBar({ badges, a }: { badges: Badge[]; a: TitleActions }) {
  const [win, setWin] = useState<TauriWindow | null>(null);
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    if (!isDesktop) return;
    let off: (() => void) | undefined;
    let alive = true;
    void import("@tauri-apps/api/window").then(async ({ getCurrentWindow }) => {
      const w = getCurrentWindow();
      if (!alive) return;
      setWin(w);
      setMaximized(await w.isMaximized());
      off = await w.onResized(async () => setMaximized(await w.isMaximized()));
    });
    return () => { alive = false; off?.(); };
  }, []);
  const live = badges.filter((b) => b !== "IDLE");
  useEffect(() => { document.title = (live.length ? "[" + live.join(" ") + "] " : "") + "TekStream"; }, [live.join(" ")]);

  return (
    <div className="titlebar" data-tauri-drag-region>
      <div className="tb-brand" data-tauri-drag-region>
        <img src="/icon.png" alt="" className="tb-icon" data-tauri-drag-region />
        <span className="tb-title" data-tauri-drag-region><span className="tek">Tek</span><span className="stream">Stream</span></span>
      </div>
      <div className="tb-badges" data-tauri-drag-region>
        {live.map((b) => <span key={b} className={"mini-badge " + b.toLowerCase()} data-tauri-drag-region>{b}</span>)}
      </div>
      <div className="tb-drag" data-tauri-drag-region />
      <div className="tb-controls">
        <button className="tb-ctl" aria-label="Pre-flight check" title="Pre-flight check" onClick={a.onPreflight}><ShieldCheck className="icon" /></button>
        <button className="tb-ctl" aria-label="Open recordings folder" title="Open recordings folder" onClick={a.onFolder}><FolderOpen className="icon" /></button>
        <button className="tb-ctl" aria-label="Settings" title="Settings" onClick={a.onSettings}><Gear className="icon" /></button>
        <button className="tb-ctl" aria-label="About TekStream" title="About TekStream" onClick={a.onAbout}><Info className="icon" /></button>
        <span className="tb-sep" />
        <button className="tb-ctl" aria-label="Minimize" title="Minimize" onClick={() => void win?.minimize()}><Glyph d={GLYPHS.min} /></button>
        <button className="tb-ctl" aria-label={maximized ? "Restore" : "Maximize"} title={maximized ? "Restore" : "Maximize"} onClick={() => void win?.toggleMaximize()}>
          <Glyph d={maximized ? GLYPHS.restore : GLYPHS.max} />
        </button>
        <button className="tb-ctl tb-close" aria-label="Close" title="Close" onClick={a.onClose}><Glyph d={GLYPHS.close} /></button>
      </div>
    </div>
  );
}
