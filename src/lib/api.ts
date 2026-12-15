// Typed wrappers round the Rust commands in src-tauri/src/lib.rs, plus the file dialogs.
import type {
  AppInfo, ChannelId, ChannelSettings, DiagnoseSummary, FfmpegStatus, MeterSnapshot, PreflightReport, ProbeReport, Profile, SceneCollection, Settings, SourcesView, Status,
} from "./types";

export const isDesktop = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
export const VERSION = "0.1.1";
export const LINKS = { github: "https://github.com/Napistu69/TekStream", releases: "https://github.com/Napistu69/TekStream/releases", overseer: "https://overseer.ae", ffmpeg: "https://ffmpeg.org/download.html" } as const;
export const IMAGE_EXTS = ["png", "jpg", "jpeg", "webp", "bmp"];

/** Every Rust command the window calls. A test checks each one is registered in lib.rs. */
export const COMMANDS = [
  "get_app_info", "get_settings", "save_settings", "get_profile", "save_profile", "get_scenes", "save_scenes",
  "start_studio", "check_ffmpeg", "probe_encoders", "list_sources", "get_meters", "set_channel", "run_preflight",
  "record_start", "record_stop", "replay_start", "replay_stop", "replay_save", "stream_start", "stream_stop",
  "get_status", "get_preview_frame", "set_stream_key", "has_stream_key", "delete_stream_key",
  "diagnose_summary", "open_external_url", "open_recordings_folder",
] as const;
export type Command = (typeof COMMANDS)[number];

async function call<T>(cmd: Command, args?: Record<string, unknown>): Promise<T> {
  if (!isDesktop) throw new Error("This is the TekStream window preview. Run the TekStream desktop app to record and stream.");
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(cmd, args);
}

export const api = {
  appInfo: () => call<AppInfo>("get_app_info"),
  getSettings: () => call<Settings>("get_settings"),
  saveSettings: (settings: Settings) => call<Settings>("save_settings", { settings }),
  getProfile: () => call<Profile>("get_profile"),
  saveProfile: (profile: Profile) => call<Profile>("save_profile", { profile }),
  getScenes: () => call<SceneCollection>("get_scenes"),
  saveScenes: (scenes: SceneCollection) => call<SceneCollection>("save_scenes", { scenes }),
  startStudio: () => call<FfmpegStatus>("start_studio"),
  checkFfmpeg: () => call<FfmpegStatus>("check_ffmpeg"),
  probeEncoders: () => call<ProbeReport>("probe_encoders"),
  listSources: () => call<SourcesView>("list_sources"),
  meters: () => call<MeterSnapshot>("get_meters"),
  setChannel: (channel: ChannelId, settings: ChannelSettings) => call<ChannelSettings>("set_channel", { channel, settings }),
  preflight: (withStream: boolean) => call<PreflightReport>("run_preflight", { withStream }),
  recordStart: () => call<string>("record_start"),
  recordStop: () => call<string | null>("record_stop"),
  replayStart: () => call<void>("replay_start"),
  replayStop: () => call<void>("replay_stop"),
  replaySave: () => call<string>("replay_save"),
  streamStart: () => call<void>("stream_start"),
  streamStop: () => call<void>("stream_stop"),
  status: () => call<Status | null>("get_status"),
  previewFrame: () => call<ArrayBuffer>("get_preview_frame"),
  setStreamKey: (key: string) => call<void>("set_stream_key", { key }),
  hasStreamKey: () => call<boolean>("has_stream_key"),
  deleteStreamKey: () => call<void>("delete_stream_key"),
  diagnose: () => call<DiagnoseSummary>("diagnose_summary"),
  openUrl: (url: string) => call<void>("open_external_url", { url }),
  openRecordings: () => call<void>("open_recordings_folder"),
};

/** Toasts sent by hotkeys and the tray. */
export async function onToast(cb: (t: { ok: boolean; text: string }) => void): Promise<() => void> {
  if (!isDesktop) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  return listen<{ ok: boolean; text: string }>("tekstream://toast", (e) => cb(e.payload));
}

export async function pickFile(title: string, extensions: string[], label: string): Promise<string | null> {
  if (!isDesktop) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const r = await open({ title, multiple: false, directory: false, filters: [{ name: label, extensions }] });
  return typeof r === "string" ? r : null;
}

export async function pickFolder(title: string): Promise<string | null> {
  if (!isDesktop) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const r = await open({ title, multiple: false, directory: true });
  return typeof r === "string" ? r : null;
}

export function errText(e: unknown): string {
  return e instanceof Error ? e.message : typeof e === "string" ? e : JSON.stringify(e);
}
