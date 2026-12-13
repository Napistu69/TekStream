import { ImagePlus, Plus, RefreshCw, Trash2 } from "lucide-react";
import { IMAGE_EXTS, pickFile } from "../lib/api";
import { newScene, sourceKey, sourceLabel, videoChoices } from "../lib/studio";
import type { Corner, Pip, SceneCollection, SourcesView } from "../lib/types";

const CORNERS: [Corner, string][] = [["topLeft", "Top left"], ["topRight", "Top right"], ["bottomLeft", "Bottom left"], ["bottomRight", "Bottom right"]];
const DEFAULT_PIP: Pip = { enabled: true, source: { kind: "image", path: "" }, corner: "bottomRight", scalePct: 25, opacityPct: 100, marginPx: 24 };

/** Scenes, the capture source (screen, window or test pattern) and the picture-in-picture overlay. */
export function SourcesPanel({ scenes, sources, busy, onChange, onRefresh }: { scenes: SceneCollection; sources: SourcesView | null; busy: boolean; onChange(s: SceneCollection): void; onRefresh(): void }) {
  const scene = scenes.scenes[scenes.active] ?? scenes.scenes[0];
  const setScene = (patch: Partial<typeof scene>) => onChange({ ...scenes, scenes: scenes.scenes.map((s, i) => (i === scenes.active ? { ...s, ...patch } : s)) });
  const choices = videoChoices(sources, scene.video);
  const pip = scene.pip;
  const setPip = (patch: Partial<Pip>) => setScene({ pip: { ...(pip ?? DEFAULT_PIP), ...patch } });
  return (
    <section className="panel glass sources">
      <h3>Scenes</h3>
      <div className="scene-row">
        <select aria-label="Scene" value={scenes.active} onChange={(e) => onChange({ ...scenes, active: Number(e.target.value) })} disabled={busy}>
          {scenes.scenes.map((s, i) => <option key={i} value={i}>{s.name}</option>)}
        </select>
        <button className="icon-btn" title="New scene" aria-label="New scene" disabled={busy} onClick={() => onChange({ ...scenes, scenes: [...scenes.scenes, newScene(scenes.scenes)], active: scenes.scenes.length })}><Plus className="icon" /></button>
        <button className="icon-btn" title="Delete this scene" aria-label="Delete this scene" disabled={busy || scenes.scenes.length < 2} onClick={() => onChange({ ...scenes, scenes: scenes.scenes.filter((_, i) => i !== scenes.active), active: 0 })}><Trash2 className="icon" /></button>
      </div>
      <label className="field">Scene name<input type="text" value={scene.name} onChange={(e) => setScene({ name: e.target.value })} /></label>
      {busy ? <p className="hint">Stop recording, the replay buffer and the stream to change scenes or sources.</p> : null}

      <h3>Capture <button className="icon-btn tiny ghost" title="Look for screens and windows again" aria-label="Refresh sources" onClick={onRefresh}><RefreshCw className="icon" /></button></h3>
      <select aria-label="Video source" value={sourceKey(scene.video)} disabled={busy} onChange={(e) => { const v = choices.find((c) => sourceKey(c) === e.target.value); if (v) setScene({ video: v }); }}>
        {choices.map((c) => <option key={sourceKey(c)} value={sourceKey(c)}>{sourceLabel(c)}</option>)}
      </select>
      {sources?.video.note ? <p className="hint">{sources.video.note}</p> : null}

      <h3>Overlay (picture-in-picture)</h3>
      <label className="check"><input type="checkbox" checked={!!pip?.enabled} disabled={busy} onChange={(e) => setPip({ enabled: e.target.checked })} /> Show an overlay</label>
      {pip?.enabled ? (
        <div className="form-col">
          <div className="seg">
            <button className={pip.source.kind === "image" ? "on" : ""} disabled={busy} onClick={() => setPip({ source: { kind: "image", path: pip.source.kind === "image" ? pip.source.path : "" } })}>Picture</button>
            <button className={pip.source.kind === "webcam" ? "on" : ""} disabled={busy || !sources?.webcams.length} title={sources?.webcams.length ? "" : "No webcam found"} onClick={() => setPip({ source: { kind: "webcam", id: sources?.webcams[0]?.id ?? "" } })}>Webcam</button>
          </div>
          {pip.source.kind === "image" ? (
            <div className="scene-row">
              <span className="ellipsis path" title={pip.source.path}>{pip.source.path || "No picture chosen"}</span>
              <button className="btn ghost small" disabled={busy} onClick={async () => { const p = await pickFile("Choose an overlay picture", IMAGE_EXTS, "Pictures"); if (p) setPip({ source: { kind: "image", path: p } }); }}><ImagePlus className="icon" />Choose</button>
            </div>
          ) : (
            <select aria-label="Webcam" value={pip.source.id} disabled={busy} onChange={(e) => setPip({ source: { kind: "webcam", id: e.target.value } })}>
              {(sources?.webcams ?? []).map((w) => <option key={w.id} value={w.id}>{w.label}</option>)}
            </select>
          )}
          <label className="field">Corner
            <select value={pip.corner} disabled={busy} onChange={(e) => setPip({ corner: e.target.value as Corner })}>{CORNERS.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select>
          </label>
          <label className="cslider"><span>Size</span><input type="range" min={5} max={60} value={pip.scalePct} disabled={busy} onChange={(e) => setPip({ scalePct: Number(e.target.value) })} /><span>{pip.scalePct}%</span></label>
          <label className="cslider"><span>Opacity</span><input type="range" min={10} max={100} value={pip.opacityPct} disabled={busy} onChange={(e) => setPip({ opacityPct: Number(e.target.value) })} /><span>{pip.opacityPct}%</span></label>
        </div>
      ) : null}
    </section>
  );
}
