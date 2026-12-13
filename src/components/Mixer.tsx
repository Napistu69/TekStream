import { Mic, MicOff, Volume2, VolumeX } from "lucide-react";
import { meterPct } from "../lib/studio";
import type { AudioDevices, ChannelId, ChannelSettings, Level, MeterSnapshot, Profile } from "../lib/types";

function Meter({ level }: { level: Level | undefined }) {
  const peak = meterPct(level?.peakDb ?? -120), rms = meterPct(level?.rmsDb ?? -120);
  return (
    <div className="vu" role="meter" aria-valuemin={-60} aria-valuemax={0} aria-valuenow={Math.round(level?.peakDb ?? -120)} title={(level ? level.peakDb.toFixed(1) : "-120") + " dB"}>
      <div className="vu-fill" style={{ width: peak + "%" }} />
      <div className="vu-rms" style={{ width: rms + "%" }} />
      {(level?.peakDb ?? -120) > -1 ? <div className="vu-clip" title="Too loud: lower the gain" /> : null}
    </div>
  );
}

function Strip({ id, label, device, devices, settings, level, onDevice, onChannel, note }: {
  id: ChannelId; label: string; device: string; devices: string[]; settings: ChannelSettings; level: Level | undefined; note?: string;
  onDevice(d: string): void; onChannel(c: ChannelSettings): void;
}) {
  const MuteIcon = id === "mic" ? (settings.muted ? MicOff : Mic) : settings.muted ? VolumeX : Volume2;
  return (
    <div className="strip">
      <div className="strip-head">
        <b>{label}</b>
        <button className={"icon-btn tiny" + (settings.muted ? " on" : "")} aria-pressed={settings.muted} aria-label={(settings.muted ? "Unmute " : "Mute ") + label} title={settings.muted ? "Unmute" : "Mute"} onClick={() => onChannel({ ...settings, muted: !settings.muted })}><MuteIcon className="icon" /></button>
      </div>
      <select aria-label={label + " device"} value={device} onChange={(e) => onDevice(e.target.value)}>
        <option value="">Off</option>
        <option value="default">System default</option>
        {devices.map((d) => <option key={d} value={d}>{d}</option>)}
      </select>
      <Meter level={level} />
      <label className="cslider"><span>Gain</span><input type="range" min={-30} max={20} step={0.5} value={settings.gainDb} onChange={(e) => onChannel({ ...settings, gainDb: Number(e.target.value) })} /><span>{settings.gainDb > 0 ? "+" : ""}{settings.gainDb.toFixed(1)} dB</span></label>
      <label className="check small"><input type="checkbox" checked={settings.noiseSuppression} onChange={(e) => onChannel({ ...settings, noiseSuppression: e.target.checked })} /> Noise suppression</label>
      {note ? <p className="hint">{note}</p> : null}
    </div>
  );
}

/** Microphone and desktop sound: device, live VU meter, gain, mute and noise suppression. */
export function Mixer({ profile, devices, meters, onProfile, onChannel }: { profile: Profile; devices: AudioDevices | null; meters: MeterSnapshot | null; onProfile(p: Profile): void; onChannel(id: ChannelId, c: ChannelSettings): void }) {
  const a = profile.audio;
  return (
    <section className="panel glass mixer">
      <h3>Sound mixer</h3>
      <Strip id="mic" label="Microphone" device={a.micDevice} devices={(devices?.inputs ?? []).map((d) => d.name)} settings={meters?.micSettings ?? a.mic} level={meters?.mic}
        onDevice={(d) => onProfile({ ...profile, audio: { ...a, micDevice: d } })} onChannel={(c) => onChannel("mic", c)} />
      <Strip id="desktop" label="Desktop sound" device={a.desktopDevice} devices={(devices?.outputs ?? []).map((d) => d.name)} settings={meters?.desktopSettings ?? a.desktop} level={meters?.desktop}
        note={devices && !devices.loopbackSupported ? "Desktop sound capture works on Windows." : undefined}
        onDevice={(d) => onProfile({ ...profile, audio: { ...a, desktopDevice: d } })} onChannel={(c) => onChannel("desktop", c)} />
      <div className="strip master"><b>Mix</b><Meter level={meters?.master} /></div>
      {meters?.problems.length ? <p className="hint warn-text">{meters.problems.join(" ")}</p> : null}
    </section>
  );
}
