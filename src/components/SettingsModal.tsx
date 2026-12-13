import { useState } from "react";
import { FileSearch, Gauge, Stethoscope } from "lucide-react";
import { Modal } from "./Modal";
import { api, errText, isDesktop, pickFile } from "../lib/api";
import { FONT_FAMILIES, MAX_FONT, MIN_FONT, THEMES, normalizeSettings, resolveTheme } from "../lib/theme";
import type { FfmpegStatus, Hotkeys, ProbeReport, Settings, ThemeName } from "../lib/types";

const HOTKEY_LABELS: [keyof Hotkeys, string][] = [["record", "Start / stop recording"], ["saveReplay", "Save replay"], ["stream", "Go live / end stream"], ["muteMic", "Mute microphone"]];

/** Settings: look (themes, colours, font), FFmpeg, hotkeys, preview, tray and the update toggle. */
export function SettingsModal({ settings, ffmpeg, onSave, onClose, toast }: { settings: Settings; ffmpeg: FfmpegStatus | null; onSave(s: Settings): Promise<void>; onClose(): void; toast(t: string, tone?: "info" | "warn" | "error"): void }) {
  const [s, setS] = useState<Settings>(settings);
  const [probe, setProbe] = useState<ProbeReport | null>(null);
  const [probing, setProbing] = useState(false);
  const [diag, setDiag] = useState<string | null>(null);
  const set = (patch: Partial<Settings>) => setS(normalizeSettings({ ...s, ...patch }));
  const v = resolveTheme(s);
  const card = (key: ThemeName, label: string, bg: string, fg: string, chip: string) => (
    <button key={key} className={"theme-card" + (s.theme === key ? " on" : "")} style={{ background: bg, color: fg }} onClick={() => set({ theme: key })}>
      <span className="tc-chip" style={{ background: chip, color: bg }}>Aa</span>{label}
    </button>
  );
  const color = (k: "text" | "accent" | "background" | "button", label: string, fallback: string) => (
    <label className="pick">{label}
      <input type="color" value={s.custom[k] ?? fallback} onChange={(e) => set({ theme: "custom", custom: { ...s.custom, [k]: e.target.value } })} />
    </label>
  );
  return (
    <Modal title="Settings" onClose={onClose} wide>
      <div className="set-group">
        <h3>Look</h3>
        <div className="theme-cards">
          {card("ember", THEMES.ember.label, THEMES.ember.vars.bg2, THEMES.ember.vars.text, THEMES.ember.vars.button)}
          {card("jungle", THEMES.jungle.label, THEMES.jungle.vars.bg3, THEMES.jungle.vars.text, THEMES.jungle.vars.button)}
          {card("custom", "Custom", v.bg2, v.text, v.button)}
        </div>
        <div className="color-row">
          {color("text", "Text", v.text)}{color("accent", "Accent", v.accent)}{color("background", "Background", v.bg2)}{color("button", "Buttons", v.button)}
        </div>
        <div className="form-row">
          <label>Font<select className="font-sel" value={s.fontFamily} onChange={(e) => set({ fontFamily: e.target.value })}>{FONT_FAMILIES.map((f) => <option key={f}>{f}</option>)}</select></label>
          <label>Text size<input type="number" min={MIN_FONT} max={MAX_FONT} value={s.fontSize} onChange={(e) => set({ fontSize: Number(e.target.value) })} /></label>
        </div>
        <p className="hint">Everything scales with the text size, and Windows display scaling (4K at 150% and up) is followed automatically.</p>
      </div>

      <div className="set-group">
        <h3>FFmpeg</h3>
        <p className="hint">{ffmpeg?.found ? "Using " + ffmpeg.version + " at " + ffmpeg.path + " (" + ffmpeg.licence + " build)." : "FFmpeg was not found. Put ffmpeg.exe next to TekStream.exe, or choose it here."}</p>
        <div className="scene-row">
          <input type="text" spellCheck={false} placeholder="Find automatically" value={s.ffmpegPath} onChange={(e) => set({ ffmpegPath: e.target.value })} />
          <button className="btn ghost small" onClick={async () => { const p = await pickFile("Choose ffmpeg.exe", ["exe", ""], "FFmpeg"); if (p) set({ ffmpegPath: p }); }}><FileSearch className="icon" />Choose</button>
          <button className="btn ghost small" disabled={probing || !isDesktop} onClick={async () => {
            setProbing(true);
            try { setProbe(await api.probeEncoders()); } catch (e) { toast(errText(e), "error"); }
            setProbing(false);
          }}><Gauge className="icon" />{probing ? "Testing..." : "Test encoders"}</button>
        </div>
        {probe ? (
          <ul className="probe">
            {probe.results.map((r) => <li key={r.id} className={r.works ? "ok-text" : "muted"}>{r.works ? "✓" : "✗"} {r.label} <code>{r.id}</code>{r.id === probe.best ? " (chosen)" : ""}</li>)}
          </ul>
        ) : null}
      </div>

      <div className="set-group">
        <h3>Hotkeys</h3>
        <label className="check"><input type="checkbox" checked={s.hotkeysEnabled} onChange={(e) => set({ hotkeysEnabled: e.target.checked })} /> Work even when TekStream is in the background</label>
        <div className="hk-grid">
          {HOTKEY_LABELS.map(([k, l]) => (
            <label key={k}>{l}<input type="text" spellCheck={false} value={s.hotkeys[k]} disabled={!s.hotkeysEnabled} onChange={(e) => setS({ ...s, hotkeys: { ...s.hotkeys, [k]: e.target.value } })} /></label>
          ))}
        </div>
        <p className="hint">Write them like Ctrl+Shift+F9. Each needs at least one of Ctrl, Shift, Alt or Win.</p>
      </div>

      <div className="set-group">
        <h3>Window</h3>
        <label className="check"><input type="checkbox" checked={s.preview} onChange={(e) => set({ preview: e.target.checked })} /> Live preview</label>
        <label className="cslider"><span>Preview</span><input type="range" min={1} max={15} value={s.previewFps} disabled={!s.preview} onChange={(e) => set({ previewFps: Number(e.target.value) })} /><span>{s.previewFps} fps</span></label>
        <label className="check"><input type="checkbox" checked={s.closeToTray} onChange={(e) => set({ closeToTray: e.target.checked })} /> Closing the window keeps TekStream running in the tray</label>
      </div>

      <div className="set-group">
        <h3>Updates</h3>
        <label className="check"><input type="checkbox" checked={s.updateCheck} onChange={(e) => set({ updateCheck: e.target.checked })} /> Show a "Check for updates" button in About</label>
        <p className="hint">Off by default. TekStream never goes online by itself, never on startup. The button only opens the GitHub releases page in your browser.</p>
      </div>

      <div className="set-group">
        <h3>Self-check</h3>
        <div className="row-btns">
          <button className="btn ghost small" disabled={!isDesktop} onClick={async () => { setDiag("Running the 10-point self-check..."); try { setDiag((await api.diagnose()).text); } catch (e) { setDiag(errText(e)); } }}><Stethoscope className="icon" />Run self-check</button>
        </div>
        {diag ? <pre className="diag">{diag}</pre> : null}
      </div>

      <div className="row-btns">
        <button className="btn" onClick={async () => { await onSave(s); onClose(); }}>Save</button>
        <button className="btn ghost" onClick={onClose}>Cancel</button>
      </div>
    </Modal>
  );
}
