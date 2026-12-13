// The shapes the Rust side sends (serde, camelCase). Kept in step with tekstream-core.

export type ThemeName = "ember" | "jungle" | "custom";
export interface CustomColors { text: string | null; accent: string | null; background: string | null; button: string | null }
export interface Hotkeys { record: string; saveReplay: string; stream: string; muteMic: string }
export interface Settings {
  theme: ThemeName; custom: CustomColors; fontFamily: string; fontSize: number; ffmpegPath: string;
  updateCheck: boolean; hotkeys: Hotkeys; hotkeysEnabled: boolean; preview: boolean; previewFps: number; closeToTray: boolean;
}

export interface ThemePreset { id: string; label: string; text: string; accent: string; background: string; button: string }
export interface Platform { id: string; label: string; server: string; serverHint: string; maxVideoKbps: number; keyHint: string }
export interface AppInfo {
  version: string; github: string; releases: string; overseer: string; ffmpegDownload: string;
  themes: ThemePreset[]; fonts: string[]; minFont: number; maxFont: number; platforms: Platform[];
  resolutions: [number, number][]; fps: number[]; replayLengths: number[]; keyStore: string; os: string;
}

export type VideoSource =
  | { kind: "testPattern" }
  | { kind: "monitor"; name: string; x: number; y: number; width: number; height: number }
  | { kind: "window"; hwnd: number; title: string }
  | { kind: "x11"; display: string };
export type Corner = "topLeft" | "topRight" | "bottomLeft" | "bottomRight";
export type PipSource = { kind: "image"; path: string } | { kind: "webcam"; id: string };
export interface Pip { enabled: boolean; source: PipSource; corner: Corner; scalePct: number; opacityPct: number; marginPx: number }
export interface Scene { name: string; video: VideoSource; pip: Pip | null }
export interface SceneCollection { version: number; scenes: Scene[]; active: number }

export interface ChannelSettings { gainDb: number; muted: boolean; noiseSuppression: boolean }
export type ChannelId = "mic" | "desktop";
export type RecordFormat = "mkv" | "fragmentedMp4";
export interface Profile {
  version: number; name: string;
  output: { width: number; height: number; fps: number; videoKbps: number; audioKbps: number; encoder: string; keyframeSec: number };
  recording: { format: RecordFormat; folder: string; remuxToMp4: boolean; keepOriginal: boolean };
  replay: { seconds: number; container: string };
  stream: { platform: string; server: string; keyRef: string };
  audio: { micDevice: string; desktopDevice: string; mic: ChannelSettings; desktop: ChannelSettings };
}

export interface Level { peakDb: number; rmsDb: number }
export interface MeterSnapshot {
  mic: Level; desktop: Level; master: Level; micSettings: ChannelSettings; desktopSettings: ChannelSettings;
  micDevice: string | null; desktopDevice: string | null; problems: string[]; underruns: number;
}

export interface Monitor { index: number; name: string; x: number; y: number; width: number; height: number; primary: boolean }
export interface WindowInfo { hwnd: number; title: string }
export interface SourceList { monitors: Monitor[]; windows: WindowInfo[]; x11: string | null; note: string }
export interface AudioDevice { name: string; isDefault: boolean; channels: number; sampleRate: number }
export interface AudioDevices { host: string; inputs: AudioDevice[]; outputs: AudioDevice[]; loopbackSupported: boolean }
export interface Webcam { id: string; label: string }
export interface SourcesView { video: SourceList; audio: AudioDevices; webcams: Webcam[] }

export interface FfmpegStatus { found: boolean; path: string | null; version: string | null; licence: string | null; encoder: string | null; workingEncoders: string[] }
export interface ProbeResult { id: string; label: string; listed: boolean; works: boolean; detail: string }
export interface ProbeReport { results: ProbeResult[]; best: string | null }

export type PreflightLevel = "pass" | "warn" | "fail";
export interface PreflightItem { name: string; level: PreflightLevel; detail: string }
export interface PreflightReport { items: PreflightItem[]; ok: boolean; encoder: string | null }

// StreamState is tagged by "state"; its fields keep Rust's snake_case names.
export type StreamState =
  | { state: "off" }
  | { state: "connecting"; attempt: number }
  | { state: "live"; since_s: number }
  | { state: "reconnecting"; attempt: number; retry_in_s: number };
export interface Progress { frame: number; fps: number; bitrateKbps: number; outTimeMs: number; dropFrames: number; dupFrames: number; speed: number; totalSize: number; ended: boolean }
export interface Status {
  badges: string[]; encoderRunning: boolean; encoder: string | null;
  recording: { path: string; elapsedS: number; bytes: number } | null;
  replay: { seconds: number; heldS: number; bytes: number } | null;
  stream: StreamState; streamReconnects: number; progress: Progress; saved: string[];
  log: { atS: number; level: string; text: string }[]; previewRunning: boolean;
}
export interface DiagnoseSummary { ok: boolean; passed: number; total: number; text: string }
