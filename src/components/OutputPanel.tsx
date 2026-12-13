import { useState } from "react";
import { Circle, Square, Radio, History, Save, KeyRound, Trash2, FolderOpen } from "lucide-react";
import { pickFolder } from "../lib/api";
import { choosePlatform } from "../lib/studio";
import type { AppInfo, FfmpegStatus, Profile, RecordFormat, Status } from "../lib/types";

export interface OutputActions {
  record(): void; stopRecord(): void; replayOn(): void; replayOff(): void; saveReplay(): void; goLive(): void; endLive(): void;
  saveKey(key: string): Promise<boolean>; deleteKey(): void;
}

/** Record, Replay Buffer + Save Replay, Go Live with presets and the key, and output quality. */
export function OutputPanel({ info, profile, status, ffmpeg, hasKey, onProfile, a }: { info: AppInfo; profile: Profile; status: Status | null; ffmpeg: FfmpegStatus | null; hasKey: boolean; onProfile(p: Profile): void; a: OutputActions }) {
  const [key, setKey] = useState("");
  const rec = !!status?.recording, replay = !!status?.replay, live = !!status && status.stream.state !== "off";
  const busy = rec || replay || live;
  const pl = info.platforms.find((p) => p.id === profile.stream.platform);
  const o = profile.output;
  const setOut = (patch: Partial<typeof o>) => onProfile({ ...profile, output: { ...o, ...patch } });
  const res = info.resolutions.map(([w, h]) => w + "x" + h);
  const cur = o.width + "x" + o.height;
  const encoders = ["auto", ...(ffmpeg?.workingEncoders ?? [])];
  if (!encoders.includes(o.encoder)) encoders.push(o.encoder);
  return (
    <section className="panel glass output">
      <h3>Output</h3>
      <div className="big-btns">
        {rec ? <button className="big-btn rec on" onClick={a.stopRecord}><Square className="icon" />Stop recording</button>
          : <button className="big-btn rec" onClick={a.record}><Circle className="icon" />Record</button>}
        {live ? <button className="big-btn live on" onClick={a.endLive}><Square className="icon" />End stream</button>
          : <button className="big-btn live" onClick={a.goLive}><Radio className="icon" />Go live</button>}
      </div>

      <h3>Replay buffer</h3>
      <div className="scene-row">
        <label className="check"><input type="checkbox" checked={replay} onChange={(e) => (e.target.checked ? a.replayOn() : a.replayOff())} /> Keep the last</label>
        <select aria-label="Replay length" value={profile.replay.seconds} disabled={replay} onChange={(e) => onProfile({ ...profile, replay: { ...profile.replay, seconds: Number(e.target.value) } })}>
          {info.replayLengths.map((s) => <option key={s} value={s}>{s} s</option>)}
        </select>
        <button className="btn small" disabled={!replay} onClick={a.saveReplay}><History className="icon" />Save replay</button>
      </div>

      <h3>Go live</h3>
      <div className="form-col">
        <label className="field">Platform
          <select value={profile.stream.platform} disabled={live} onChange={(e) => onProfile(choosePlatform(profile, info.platforms, e.target.value))}>
            {info.platforms.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
          </select>
        </label>
        <label className="field">Server address
          <input type="text" spellCheck={false} placeholder="rtmp:// or rtmps://" value={profile.stream.server} disabled={live} onChange={(e) => onProfile({ ...profile, stream: { ...profile.stream, server: e.target.value } })} />
        </label>
        {pl ? <p className="hint">{pl.serverHint}</p> : null}
        <label className="field">Stream key {hasKey ? <span className="ok-text">(saved)</span> : null}
          <div className="scene-row">
            <input type="password" autoComplete="off" spellCheck={false} placeholder={hasKey ? "Saved. Type a new one to replace it." : "Paste your stream key"} value={key} onChange={(e) => setKey(e.target.value)} />
            <button className="btn small" disabled={!key.trim()} onClick={async () => { if (await a.saveKey(key)) setKey(""); }}><KeyRound className="icon" />Save key</button>
            <button className="icon-btn" title="Remove the saved key" aria-label="Remove the saved key" disabled={!hasKey} onClick={a.deleteKey}><Trash2 className="icon" /></button>
          </div>
        </label>
        <p className="hint">{pl?.keyHint ? pl.keyHint + ". " : ""}Kept in {info.keyStore}, never in a settings file, never in logs.</p>
      </div>

      <h3>Quality</h3>
      <div className="form-row">
        <label>Size<select value={res.includes(cur) ? cur : cur} disabled={busy} onChange={(e) => { const [w, h] = e.target.value.split("x").map(Number); setOut({ width: w, height: h }); }}>
          {(res.includes(cur) ? res : [cur, ...res]).map((r) => <option key={r} value={r}>{r}</option>)}
        </select></label>
        <label>FPS<select value={o.fps} disabled={busy} onChange={(e) => setOut({ fps: Number(e.target.value) })}>{info.fps.map((f) => <option key={f} value={f}>{f}</option>)}</select></label>
        <label>Video kb/s<input type="number" min={300} max={100000} step={500} value={o.videoKbps} disabled={busy} onChange={(e) => setOut({ videoKbps: Number(e.target.value) })} /></label>
        <label>Encoder<select value={o.encoder} disabled={busy} onChange={(e) => setOut({ encoder: e.target.value })}>{encoders.map((x) => <option key={x} value={x}>{x === "auto" ? "Best available" + (ffmpeg?.encoder ? " (" + ffmpeg.encoder + ")" : "") : x}</option>)}</select></label>
      </div>
      {pl && o.videoKbps > pl.maxVideoKbps ? <p className="hint warn-text">{pl.label} recommends at most {pl.maxVideoKbps} kb/s.</p> : null}

      <h3>Recording</h3>
      <div className="form-col">
        <div className="seg">
          {([["mkv", "MKV (crash-safe)"], ["fragmentedMp4", "Fragmented MP4"]] as [RecordFormat, string][]).map(([v, l]) => (
            <button key={v} className={profile.recording.format === v ? "on" : ""} disabled={busy} onClick={() => onProfile({ ...profile, recording: { ...profile.recording, format: v } })}>{l}</button>
          ))}
        </div>
        <label className="check"><input type="checkbox" checked={profile.recording.remuxToMp4} disabled={busy} onChange={(e) => onProfile({ ...profile, recording: { ...profile.recording, remuxToMp4: e.target.checked } })} /> Make an MP4 copy when I stop</label>
        <label className="check"><input type="checkbox" checked={profile.recording.keepOriginal} disabled={busy || !profile.recording.remuxToMp4} onChange={(e) => onProfile({ ...profile, recording: { ...profile.recording, keepOriginal: e.target.checked } })} /> Keep the original file too</label>
        <div className="scene-row">
          <span className="ellipsis path" title={profile.recording.folder || "Videos/TekStream"}>{profile.recording.folder || "Videos\\TekStream (default)"}</span>
          <button className="btn ghost small" disabled={busy} onClick={async () => { const f = await pickFolder("Where should recordings go?"); if (f) onProfile({ ...profile, recording: { ...profile.recording, folder: f } }); }}><FolderOpen className="icon" />Change</button>
          {profile.recording.folder ? <button className="btn ghost small" disabled={busy} onClick={() => onProfile({ ...profile, recording: { ...profile.recording, folder: "" } })}><Save className="icon" />Default</button> : null}
        </div>
      </div>
    </section>
  );
}
