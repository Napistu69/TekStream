import { GitBranch, Globe, Download, RefreshCw } from "lucide-react";
import { Modal } from "./Modal";
import { api, LINKS, VERSION } from "../lib/api";

/** About: what TekStream is, the MIT licence in plain words, and the two links. */
export function AboutModal({ updateCheck, onClose, toast }: { updateCheck: boolean; onClose(): void; toast(t: string, tone?: "info" | "warn" | "error"): void }) {
  const open = (u: string) => api.openUrl(u).catch((e) => toast(String(e), "error"));
  return (
    <Modal title="About" onClose={onClose}>
      <div className="about">
        <img src="/icon.png" alt="" className="about-icon" />
        <div className="brand brand-lg"><span className="tek">Tek</span><span className="stream">Stream</span></div>
        <span className="muted">Version {VERSION}</span>
        <p>Record your screen and go live at the same time, with one encode. Recordings survive crashes, the replay buffer keeps the last moments, and your stream key stays in the Windows key store.</p>
        <p>No account, no cloud, no telemetry. TekStream uses your own FFmpeg as a separate program.</p>
        <p className="small muted">MIT licence: free to use, copy, change and share, including for money, as long as the licence notice stays with it. It comes with no warranty. © 2026 Napištu / TekTribe Ecosystem.</p>
        <div className="row-btns center">
          <button className="btn" onClick={() => open(LINKS.github)}><GitBranch className="icon" />GitHub</button>
          <button className="btn ghost" onClick={() => open(LINKS.overseer)}><Globe className="icon" />overseer.ae</button>
          <button className="btn ghost" onClick={() => open(LINKS.ffmpeg)}><Download className="icon" />Get FFmpeg</button>
          {updateCheck ? <button className="btn ghost" onClick={() => open(LINKS.releases)}><RefreshCw className="icon" />Check for updates</button> : null}
        </div>
        <p className="hint">{LINKS.github} · {LINKS.overseer}</p>
      </div>
    </Modal>
  );
}
