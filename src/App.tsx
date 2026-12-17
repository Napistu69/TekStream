import { useCallback, useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";
import { TitleBar } from "./components/TitleBar";
import { Preview } from "./components/Preview";
import { SourcesPanel } from "./components/SourcesPanel";
import { Mixer } from "./components/Mixer";
import { OutputPanel } from "./components/OutputPanel";
import { PreflightModal } from "./components/PreflightModal";
import { SettingsModal } from "./components/SettingsModal";
import { AboutModal } from "./components/AboutModal";
import { Toasts, type Toast } from "./components/Toasts";
import { api, errText, isDesktop, onToast } from "./lib/api";
import { applyTheme, DEFAULT_SETTINGS, normalizeSettings } from "./lib/theme";
import { badges, decide } from "./lib/studio";
import type { AppInfo, ChannelId, ChannelSettings, FfmpegStatus, MeterSnapshot, PreflightReport, Profile, SceneCollection, Settings, SourcesView, Status } from "./lib/types";

/** What the window shows without the desktop app (the plain browser preview). */
const PREVIEW_INFO: AppInfo = {
  version: "0.1.2", github: "https://github.com/Napistu69/TekStream", releases: "https://github.com/Napistu69/TekStream/releases", overseer: "https://overseer.ae", ffmpegDownload: "https://ffmpeg.org/download.html",
  themes: [], fonts: [], minFont: 11, maxFont: 24,
  platforms: [{ id: "twitch", label: "Twitch", server: "rtmp://live.twitch.tv/app", serverHint: "", maxVideoKbps: 6000, keyHint: "" }, { id: "custom", label: "Custom RTMP / RTMPS", server: "", serverHint: "", maxVideoKbps: 50000, keyHint: "" }],
  resolutions: [[1920, 1080], [1280, 720]], fps: [30, 60], replayLengths: [15, 30, 60, 120], keyStore: "the system key store", os: "windows",
};
const PREVIEW_PROFILE: Profile = {
  version: 1, name: "default",
  output: { width: 1920, height: 1080, fps: 60, videoKbps: 6000, audioKbps: 160, encoder: "auto", keyframeSec: 2 },
  recording: { format: "mkv", folder: "", remuxToMp4: true, keepOriginal: false },
  replay: { seconds: 30, container: "mp4" },
  stream: { platform: "twitch", server: "rtmp://live.twitch.tv/app", keyRef: "TekStream/stream-key/default" },
  audio: { micDevice: "default", desktopDevice: "default", mic: { gainDb: 0, muted: false, noiseSuppression: true }, desktop: { gainDb: 0, muted: false, noiseSuppression: false } },
};
const PREVIEW_SCENES: SceneCollection = { version: 1, scenes: [{ name: "Main", video: { kind: "testPattern" }, pip: null }], active: 0 };

type Pending = { report: PreflightReport; purpose: "record" | "live" | "check" } | null;

export default function App() {
  const [ready, setReady] = useState(false);
  const [info, setInfo] = useState<AppInfo>(PREVIEW_INFO);
  const [settings, setSettings] = useState<Settings>(DEFAULT_SETTINGS);
  const [profile, setProfile] = useState<Profile>(PREVIEW_PROFILE);
  const [scenes, setScenes] = useState<SceneCollection>(PREVIEW_SCENES);
  const [sources, setSources] = useState<SourcesView | null>(null);
  const [ffmpeg, setFfmpeg] = useState<FfmpegStatus | null>(null);
  const [status, setStatus] = useState<Status | null>(null);
  const [meters, setMeters] = useState<MeterSnapshot | null>(null);
  const [hasKey, setHasKey] = useState(false);
  const [modal, setModal] = useState<"settings" | "about" | null>(null);
  const [pending, setPending] = useState<Pending>(null);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const seq = useRef(0);

  const toast = useCallback((text: string, tone: Toast["tone"] = "info") => {
    const id = ++seq.current;
    setToasts((t) => [...t.slice(-3), { id, text, tone }]);
    window.setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), tone === "error" ? 9000 : 5000);
  }, []);
  const guard = useCallback(async <T,>(p: Promise<T>, ok?: (v: T) => string | null): Promise<T | undefined> => {
    try { const v = await p; const m = ok?.(v); if (m) toast(m); return v; } catch (e) { toast(errText(e), "error"); return undefined; }
  }, [toast]);

  useEffect(() => { applyTheme(settings); }, [settings]);

  // Load everything, then wake the studio (finds FFmpeg, tests encoders, starts the preview).
  useEffect(() => {
    if (!isDesktop) { setReady(true); return; }
    let off: (() => void) | undefined;
    void (async () => {
      try {
        const [i, s, p, sc, k] = await Promise.all([api.appInfo(), api.getSettings(), api.getProfile(), api.getScenes(), api.hasStreamKey().catch(() => false)]);
        setInfo(i); setSettings(normalizeSettings(s)); setProfile(p); setScenes(sc); setHasKey(k);
      } catch (e) { toast(errText(e), "error"); }
      setReady(true);
      off = await onToast((t) => toast(t.text, t.ok ? "info" : "warn"));
      void api.listSources().then(setSources).catch(() => {});
      try { setFfmpeg(await api.startStudio()); } catch (e) { toast(errText(e), "warn"); setFfmpeg(await api.checkFfmpeg().catch(() => null)); }
    })();
    return () => off?.();
  }, [toast]);

  // Status twice a second, meters ten times a second.
  useEffect(() => {
    if (!isDesktop) return;
    const a = window.setInterval(() => { void api.status().then(setStatus).catch(() => {}); }, 500);
    const b = window.setInterval(() => { void api.meters().then(setMeters).catch(() => {}); }, 100);
    return () => { window.clearInterval(a); window.clearInterval(b); };
  }, []);

  const saveProfile = async (p: Profile) => { setProfile(p); const v = await guard(api.saveProfile(p)); if (v) setProfile(v); else setProfile(await api.getProfile()); };
  const saveScenes = async (s: SceneCollection) => { setScenes(s); const v = await guard(api.saveScenes(s)); if (v) setScenes(v); else setScenes(await api.getScenes()); };
  const setChannel = async (id: ChannelId, c: ChannelSettings) => { await guard(api.setChannel(id, c)); };

  const startRecord = () => guard(api.recordStart(), (p) => "Recording to " + p);
  const startLive = () => guard(api.streamStart(), () => "Going live...");
  const withPreflight = async (purpose: "record" | "live") => {
    const r = await guard(api.preflight(purpose === "live"));
    if (!r) return;
    if (decide(r) === "start") void (purpose === "live" ? startLive() : startRecord());
    else setPending({ report: r, purpose });
  };

  const b = badges(status);
  const busy = !!status && (!!status.recording || !!status.replay || status.stream.state !== "off");
  if (!ready) return <div className="app loading"><Loader2 className="icon big spin" /></div>;
  return (
    <div className="app">
      <TitleBar badges={b} a={{
        onPreflight: async () => { const r = await guard(api.preflight(true)); if (r) setPending({ report: r, purpose: "check" }); },
        onFolder: () => void guard(api.openRecordings()),
        onSettings: () => setModal("settings"),
        onAbout: () => setModal("about"),
        onClose: () => void import("@tauri-apps/api/window").then(({ getCurrentWindow }) => getCurrentWindow().close()).catch(() => {}),
      }} />
      <div className="shell studio">
        <SourcesPanel scenes={scenes} sources={sources} busy={busy} onChange={saveScenes} onRefresh={() => void guard(api.listSources()).then((s) => s && setSources(s))} />
        <div className="center-col">
          <Preview status={status} fps={settings.previewFps} enabled={settings.preview} width={profile.output.width} height={profile.output.height} />
          <Mixer profile={profile} devices={sources?.audio ?? null} meters={meters} onProfile={saveProfile} onChannel={setChannel} />
          {!isDesktop ? <p className="hint pad">This is the window preview in a browser. Run TekStream.exe to record and stream.</p> : null}
          {ffmpeg && !ffmpeg.found ? <p className="hint pad warn-text">FFmpeg was not found. <button className="linkish" onClick={() => void api.openUrl(info.ffmpegDownload)}>Get FFmpeg</button>, put ffmpeg.exe next to TekStream.exe, or choose it in Settings.</p> : null}
        </div>
        <OutputPanel info={info} profile={profile} status={status} ffmpeg={ffmpeg} hasKey={hasKey} onProfile={saveProfile} a={{
          record: () => void withPreflight("record"),
          stopRecord: () => void guard(api.recordStop(), (p) => (p ? "Saved: " + p : "Recording stopped.")),
          replayOn: () => void guard(api.replayStart(), () => "Replay buffer on: keeping the last " + profile.replay.seconds + " s."),
          replayOff: () => void guard(api.replayStop()),
          saveReplay: () => void guard(api.replaySave(), (p) => "Replay saved: " + p),
          goLive: () => void withPreflight("live"),
          endLive: () => void guard(api.streamStop(), () => "Stream ended."),
          saveKey: async (k) => { const ok = (await guard(api.setStreamKey(k), () => "Stream key saved in " + info.keyStore + ".")) !== undefined; setHasKey(await api.hasStreamKey().catch(() => ok)); return ok; },
          deleteKey: async () => { await guard(api.deleteStreamKey(), () => "Stream key removed."); setHasKey(await api.hasStreamKey().catch(() => false)); },
        }} />
      </div>
      {pending ? <PreflightModal report={pending.report} purpose={pending.purpose} onClose={() => setPending(null)} onStart={() => { const p = pending.purpose; setPending(null); void (p === "live" ? startLive() : startRecord()); }} /> : null}
      {modal === "settings" ? <SettingsModal settings={settings} ffmpeg={ffmpeg} toast={toast} onClose={() => setModal(null)} onSave={async (s) => {
        const v = await guard(api.saveSettings(s), () => "Settings saved.");
        if (v) { setSettings(normalizeSettings(v)); setFfmpeg(await api.startStudio().catch(() => null)); } else if (!isDesktop) setSettings(normalizeSettings(s));
      }} /> : null}
      {modal === "about" ? <AboutModal updateCheck={settings.updateCheck} toast={toast} onClose={() => setModal(null)} /> : null}
      <Toasts items={toasts} onDismiss={(id) => setToasts((t) => t.filter((x) => x.id !== id))} />
    </div>
  );
}
