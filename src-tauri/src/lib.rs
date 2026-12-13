//! TekStream desktop shell: the bridge between the glass window and tekstream-core.
//! Every Tauri command is a thin wrapper round an AppState method, so the whole bridge is tested
//! without a window (see tests.rs). The only doors to the outside are open_external_url, which
//! accepts nothing but TekStream's GitHub pages, overseer.ae and the FFmpeg download page, and
//! open_recordings_folder, which opens only the recordings folder.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use tauri::ipc::Response;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_opener::OpenerExt;
use tekstream_core::audio::{self, AudioDevices, AudioEngine, ChannelId, ChannelSettings, MeterSnapshot};
use tekstream_core::credentials::KeyStore;
use tekstream_core::diagnose::Report;
use tekstream_core::encoders::{self, ProbeReport};
use tekstream_core::ffmpeg::{self, Ffmpeg};
use tekstream_core::pipeline::{AudioInput, EncoderPlan, PreviewOut};
use tekstream_core::preflight;
use tekstream_core::scene::{self, Profile, SceneCollection};
use tekstream_core::settings::{self, Settings, ThemePreset};
use tekstream_core::sources::{self, SourceList, Webcam};
use tekstream_core::stream::{self, Platform};
use tekstream_core::studio::{Status, StreamState, Studio, StudioPlan};

pub mod hotkeys;

pub type CmdResult<T> = Result<T, String>;

pub const TAURI_CONF: &str = include_str!("../tauri.conf.json");
pub const CAPABILITIES: &str = include_str!("../capabilities/default.json");
pub const LINKED_CRATES: &str = include_str!(concat!(env!("OUT_DIR"), "/linked-crates.txt"));
pub const LINKS: [&str; 4] = [tekstream_core::GITHUB, tekstream_core::RELEASES, tekstream_core::OVERSEER, tekstream_core::FFMPEG_DOWNLOAD];
pub const SETTINGS_FILE: &str = "settings.json";
const PREVIEW_WIDTH: u32 = 960;

/// The headless self-test behind "TekStream --diagnose": the ten engine checks, with the
/// window and permission check folded into check 2.
pub fn diagnose() -> Report {
    let window = || check_window_config(TAURI_CONF, CAPABILITIES);
    tekstream_core::diagnose::run(LINKED_CRATES, None, Some(&window))
}

/// Frameless, offline window; no network, shell, file-system or opener permission.
pub fn check_window_config(conf: &str, caps: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(conf).map_err(|e| format!("tauri.conf.json: {e}"))?;
    let w = &v["app"]["windows"][0];
    if w["decorations"] != serde_json::json!(false) || w["shadow"] != serde_json::json!(false) {
        return Err("the window must be frameless (decorations and shadow off)".into());
    }
    if v["productName"] != serde_json::json!("TekStream") || v["mainBinaryName"] != serde_json::json!("TekStream") || v["version"].as_str() != Some(tekstream_core::VERSION) {
        return Err("product name, binary name or version does not match".into());
    }
    let csp = v["app"]["security"]["csp"].as_str().unwrap_or("");
    if csp.is_empty() || csp.contains("https:") || csp.contains("http://*") || csp.contains("ws:") {
        return Err(format!("content policy allows the network: {csp}"));
    }
    let c: serde_json::Value = serde_json::from_str(caps).map_err(|e| format!("capabilities: {e}"))?;
    let perms = c["permissions"].to_string();
    for bad in ["opener", "http", "shell", "fs:", "clipboard", "updater", "websocket"] {
        if perms.contains(bad) {
            return Err(format!("window permission \"{bad}\" is not allowed"));
        }
    }
    Ok("frameless glass window; no network, shell, file or opener permission".into())
}

/// Open TekStream's GitHub pages, overseer.ae or the FFmpeg download page. Nothing else passes.
pub fn check_link(url: &str) -> CmdResult<&'static str> {
    LINKS.iter().find(|l| **l == url).copied().ok_or_else(|| "TekStream only opens its own GitHub page, overseer.ae and the FFmpeg download page.".to_string())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What a hotkey or a tray menu item asks for.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Record,
    SaveReplay,
    Stream,
    MuteMic,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: &'static str,
    pub github: &'static str,
    pub releases: &'static str,
    pub overseer: &'static str,
    pub ffmpeg_download: &'static str,
    pub themes: Vec<ThemePreset>,
    pub fonts: Vec<&'static str>,
    pub min_font: u32,
    pub max_font: u32,
    pub platforms: Vec<Platform>,
    pub resolutions: Vec<(u32, u32)>,
    pub fps: Vec<u32>,
    pub replay_lengths: Vec<u32>,
    pub key_store: String,
    pub os: &'static str,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegStatus {
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub licence: Option<String>,
    pub encoder: Option<String>,
    pub working_encoders: Vec<String>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SourcesView {
    pub video: SourceList,
    pub audio: AudioDevices,
    pub webcams: Vec<Webcam>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DiagnoseSummary {
    pub ok: bool,
    pub passed: usize,
    pub total: usize,
    pub text: String,
}

pub struct AppState {
    data_dir: PathBuf,
    settings: Mutex<Settings>,
    profile: Mutex<Profile>,
    scenes: Mutex<SceneCollection>,
    ffmpeg: Mutex<Option<Ffmpeg>>,
    probe: Mutex<Option<ProbeReport>>,
    studio: Mutex<Option<Arc<Studio>>>,
    audio: Arc<Mutex<AudioEngine>>,
    keys: Box<dyn KeyStore>,
    open_devices: bool,
}

fn device(name: &str) -> Option<&str> {
    let n = name.trim();
    (!n.is_empty()).then_some(n)
}

impl AppState {
    /// open_devices=false keeps the sound cards closed (tests and headless use).
    pub fn new(data_dir: PathBuf, keys: Box<dyn KeyStore>, open_devices: bool) -> AppState {
        std::fs::create_dir_all(&data_dir).ok();
        let settings = Settings::load(&data_dir.join(SETTINGS_FILE)).normalized();
        let profile = scene::load_json::<Profile>(&data_dir.join(scene::PROFILE_FILE)).normalized();
        let scenes = scene::load_json::<SceneCollection>(&data_dir.join(scene::SCENES_FILE)).normalized();
        let st = AppState {
            data_dir,
            settings: Mutex::new(settings),
            profile: Mutex::new(profile.clone()),
            scenes: Mutex::new(scenes),
            ffmpeg: Mutex::new(None),
            probe: Mutex::new(None),
            studio: Mutex::new(None),
            audio: Arc::new(Mutex::new(AudioEngine::new())),
            keys,
            open_devices,
        };
        st.apply_audio(&profile, true);
        st
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn preview_path(&self) -> PathBuf {
        self.data_dir.join("preview.jpg")
    }

    fn apply_audio(&self, p: &Profile, reopen: bool) {
        let mut a = lock(&self.audio);
        if self.open_devices && reopen {
            a.set_devices(device(&p.audio.mic_device), device(&p.audio.desktop_device));
        }
        a.set_channel(ChannelId::Mic, p.audio.mic);
        a.set_channel(ChannelId::Desktop, p.audio.desktop);
    }

    pub fn app_info(&self) -> AppInfo {
        AppInfo {
            version: tekstream_core::VERSION,
            github: tekstream_core::GITHUB,
            releases: tekstream_core::RELEASES,
            overseer: tekstream_core::OVERSEER,
            ffmpeg_download: tekstream_core::FFMPEG_DOWNLOAD,
            themes: settings::THEMES.to_vec(),
            fonts: settings::FONTS.to_vec(),
            min_font: settings::MIN_FONT,
            max_font: settings::MAX_FONT,
            platforms: stream::PLATFORMS.to_vec(),
            resolutions: scene::RESOLUTIONS.to_vec(),
            fps: scene::FPS.to_vec(),
            replay_lengths: tekstream_core::replay::LENGTHS.to_vec(),
            key_store: self.keys.describe(),
            os: std::env::consts::OS,
        }
    }

    // ---- settings ----

    pub fn get_settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn close_to_tray(&self) -> bool {
        lock(&self.settings).close_to_tray
    }

    /// Saves settings. A new FFmpeg path is picked up once nothing is recording or live.
    pub fn save_settings(&self, s: Settings) -> CmdResult<Settings> {
        let s = s.normalized();
        let old = self.get_settings();
        if s.ffmpeg_path != old.ffmpeg_path {
            if self.busy() {
                return Err("Stop recording, streaming and the replay buffer before changing the FFmpeg path.".into());
            }
            self.reset_ffmpeg();
        }
        s.save(&self.data_dir.join(SETTINGS_FILE))?;
        *lock(&self.settings) = s.clone();
        if let Some(studio) = lock(&self.studio).clone() {
            studio.set_preview(self.preview_out(&s));
        }
        Ok(s)
    }

    fn preview_out(&self, s: &Settings) -> Option<PreviewOut> {
        s.preview.then(|| PreviewOut { path: self.preview_path(), width: PREVIEW_WIDTH, fps: s.preview_fps })
    }

    // ---- FFmpeg, encoders, studio ----

    fn reset_ffmpeg(&self) {
        if let Some(s) = lock(&self.studio).take() {
            s.shutdown();
        }
        *lock(&self.ffmpeg) = None;
        *lock(&self.probe) = None;
    }

    fn busy(&self) -> bool {
        lock(&self.studio).as_ref().is_some_and(|s| {
            let st = s.status();
            st.recording.is_some() || st.replay.is_some() || st.stream != StreamState::Off
        })
    }

    pub fn ensure_ffmpeg(&self) -> CmdResult<Ffmpeg> {
        if let Some(f) = lock(&self.ffmpeg).clone() {
            return Ok(f);
        }
        let custom = self.get_settings().ffmpeg_path;
        // A path chosen in Settings is used as-is: never silently swapped for another FFmpeg.
        let f = match device(&custom) {
            Some(c) => ffmpeg::identify(Path::new(c)).ok_or_else(|| format!("FFmpeg was not found at {c} (the path chosen in Settings). Choose ffmpeg.exe again, or clear the path to search automatically."))?,
            None => ffmpeg::discover(None).ok_or("FFmpeg was not found. Put ffmpeg.exe next to TekStream.exe, add it to PATH, or choose it in Settings. TekStream never downloads it for you.")?,
        };
        *lock(&self.ffmpeg) = Some(f.clone());
        Ok(f)
    }

    pub fn ffmpeg_status(&self) -> FfmpegStatus {
        let ff = self.ensure_ffmpeg().ok();
        let probe = lock(&self.probe).clone();
        FfmpegStatus {
            found: ff.is_some(),
            path: ff.as_ref().map(|f| f.path.display().to_string()),
            version: ff.as_ref().map(|f| f.version.clone()),
            licence: ff.as_ref().map(|f| format!("{:?}", f.licence)),
            encoder: probe.as_ref().and_then(|p| p.best.clone()),
            working_encoders: probe.map(|p| p.working().iter().map(|s| s.to_string()).collect()).unwrap_or_default(),
        }
    }

    /// Test-encodes three black frames with every known encoder. Takes a few seconds.
    pub fn probe_encoders(&self) -> CmdResult<ProbeReport> {
        let ff = self.ensure_ffmpeg()?;
        let r = encoders::probe(&ff)?;
        *lock(&self.probe) = Some(r.clone());
        Ok(r)
    }

    fn ensure_probe(&self) -> CmdResult<ProbeReport> {
        if let Some(p) = lock(&self.probe).clone() {
            return Ok(p);
        }
        self.probe_encoders()
    }

    fn studio(&self) -> CmdResult<Arc<Studio>> {
        if let Some(s) = lock(&self.studio).clone() {
            return Ok(s);
        }
        let ff = self.ensure_ffmpeg()?;
        let s = Arc::new(Studio::new(ff.path.clone(), Some(self.audio.clone())));
        s.set_preview(self.preview_out(&self.get_settings()));
        *lock(&self.studio) = Some(s.clone());
        Ok(s)
    }

    /// The plan the studio runs: active scene + profile + resolved encoder.
    pub fn build_plan(&self) -> CmdResult<StudioPlan> {
        let p = lock(&self.profile).clone();
        let scene = lock(&self.scenes).active_scene().clone();
        let probe = self.ensure_probe()?;
        let encoder = preflight::resolve_encoder(&p.output.encoder, Some(&probe))?;
        let o = &p.output;
        Ok(StudioPlan {
            encoder: EncoderPlan { video: scene.video, pip: scene.pip.filter(|x| x.enabled), audio: AudioInput::MixerPipe, width: o.width, height: o.height, fps: o.fps, video_kbps: o.video_kbps, audio_kbps: o.audio_kbps, keyframe_sec: o.keyframe_sec, encoder, preview: None },
            record_format: p.recording.format,
            record_dir: p.recording_dir(),
            remux_to_mp4: p.recording.remux_to_mp4,
            keep_original: p.recording.keep_original,
            replay_seconds: p.replay.seconds,
            replay_container: p.replay.container.clone(),
        })
    }

    fn apply_plan(&self) -> CmdResult<()> {
        let plan = self.build_plan()?;
        self.studio()?.set_plan(plan)
    }

    /// First call from the window: find FFmpeg, probe encoders, start the live preview.
    pub fn start_studio(&self) -> CmdResult<FfmpegStatus> {
        self.ensure_probe()?;
        self.apply_plan()?;
        Ok(self.ffmpeg_status())
    }

    // ---- profile and scenes ----

    fn secrets(&self, profile: &Profile) -> Vec<String> {
        self.keys.get(&profile.name).ok().flatten().into_iter().collect()
    }

    pub fn get_profile(&self) -> Profile {
        lock(&self.profile).clone()
    }

    pub fn save_profile(&self, p: Profile) -> CmdResult<Profile> {
        let p = p.normalized();
        let old = std::mem::replace(&mut *lock(&self.profile), p.clone());
        let result = (|| {
            let secrets = self.secrets(&p);
            let refs: Vec<&str> = secrets.iter().map(|s| s.as_str()).collect();
            scene::to_json_checked(&p, &refs)?;
            if lock(&self.studio).is_some() {
                self.apply_plan()?;
            }
            scene::save_json(&self.data_dir.join(scene::PROFILE_FILE), &p, &refs)
        })();
        if let Err(e) = result {
            *lock(&self.profile) = old;
            return Err(e);
        }
        let reopen = old.audio.mic_device != p.audio.mic_device || old.audio.desktop_device != p.audio.desktop_device;
        self.apply_audio(&p, reopen);
        Ok(p)
    }

    pub fn get_scenes(&self) -> SceneCollection {
        lock(&self.scenes).clone()
    }

    pub fn save_scenes(&self, s: SceneCollection) -> CmdResult<SceneCollection> {
        let s = s.normalized();
        let old = std::mem::replace(&mut *lock(&self.scenes), s.clone());
        let result = (|| {
            if lock(&self.studio).is_some() {
                self.apply_plan()?;
            }
            let secrets = self.secrets(&self.get_profile());
            let refs: Vec<&str> = secrets.iter().map(|s| s.as_str()).collect();
            scene::save_json(&self.data_dir.join(scene::SCENES_FILE), &s, &refs)
        })();
        if let Err(e) = result {
            *lock(&self.scenes) = old;
            return Err(e);
        }
        Ok(s)
    }

    // ---- sources and sound ----

    pub fn sources(&self) -> SourcesView {
        let ff = self.ensure_ffmpeg().ok();
        SourcesView { video: sources::list(), audio: audio::list_devices(), webcams: sources::webcams(ff.as_ref().map(|f| f.path.as_path())) }
    }

    pub fn meters(&self) -> MeterSnapshot {
        lock(&self.audio).meters()
    }

    /// Gain, mute or noise suppression for one channel; remembered in the profile.
    pub fn set_channel(&self, id: ChannelId, s: ChannelSettings) -> CmdResult<ChannelSettings> {
        let s = s.normalized();
        lock(&self.audio).set_channel(id, s);
        let mut p = self.get_profile();
        match id {
            ChannelId::Mic => p.audio.mic = s,
            ChannelId::Desktop => p.audio.desktop = s,
        }
        let secrets = self.secrets(&p);
        let refs: Vec<&str> = secrets.iter().map(|s| s.as_str()).collect();
        scene::save_json(&self.data_dir.join(scene::PROFILE_FILE), &p, &refs)?;
        *lock(&self.profile) = p;
        Ok(s)
    }

    // ---- stream key (Windows Credential Manager) ----

    pub fn set_stream_key(&self, key: &str) -> CmdResult<()> {
        if key.trim().is_empty() {
            return Err("Paste your stream key first.".into());
        }
        let key = stream::validate_key(key)?;
        self.keys.set(&self.get_profile().name, &key)
    }

    pub fn has_stream_key(&self) -> CmdResult<bool> {
        Ok(self.keys.get(&self.get_profile().name)?.is_some_and(|k| !k.is_empty()))
    }

    pub fn delete_stream_key(&self) -> CmdResult<()> {
        self.keys.delete(&self.get_profile().name)
    }

    // ---- pre-flight ----

    pub fn preflight(&self, with_stream: bool) -> CmdResult<preflight::Report> {
        let ff = self.ensure_ffmpeg().ok();
        let probe = match ff {
            Some(_) => self.ensure_probe().ok(),
            None => None,
        };
        let p = self.get_profile();
        let scene = self.get_scenes().active_scene().clone();
        let list = sources::list();
        let key_present = self.has_stream_key().unwrap_or(false);
        let dir = p.recording_dir();
        let stream = with_stream.then(|| preflight::StreamInput { platform: &p.stream.platform, server: &p.stream.server, key_present });
        Ok(preflight::run(&preflight::Input {
            ffmpeg: ff.as_ref(),
            probe: probe.as_ref(),
            encoder: &p.output.encoder,
            video: &scene.video,
            pip: scene.pip.as_ref(),
            sources: Some(&list),
            webcams: None,
            output_dir: &dir,
            video_kbps: p.output.video_kbps,
            audio_kbps: p.output.audio_kbps,
            stream,
        }))
    }

    // ---- outputs ----

    fn ready_studio(&self) -> CmdResult<Arc<Studio>> {
        let s = self.studio()?;
        if s.plan().is_none() {
            self.apply_plan()?;
        }
        Ok(s)
    }

    pub fn record_start(&self) -> CmdResult<String> {
        Ok(self.ready_studio()?.start_recording()?.display().to_string())
    }

    pub fn record_stop(&self) -> CmdResult<Option<String>> {
        Ok(self.studio()?.stop_recording().map(|p| p.display().to_string()))
    }

    pub fn replay_start(&self) -> CmdResult<()> {
        self.ready_studio()?.start_replay()
    }

    pub fn replay_stop(&self) -> CmdResult<()> {
        self.studio()?.stop_replay();
        Ok(())
    }

    pub fn replay_save(&self) -> CmdResult<String> {
        Ok(self.studio()?.save_replay()?.display().to_string())
    }

    pub fn stream_start(&self) -> CmdResult<()> {
        let p = self.get_profile();
        let key = self.keys.get(&p.name)?.unwrap_or_default();
        let server = if p.stream.server.is_empty() { stream::platform(&p.stream.platform).map(|x| x.server.to_string()).unwrap_or_default() } else { p.stream.server.clone() };
        if server.is_empty() {
            return Err("Paste the stream server address (RTMP or RTMPS URL) from your platform's dashboard first.".into());
        }
        if key.is_empty() && p.stream.platform != "custom" {
            return Err("Add your stream key under Go Live first. It is kept in the system key store, never in a file.".into());
        }
        let url = stream::full_url(&server, &key)?;
        self.ready_studio()?.start_stream(&url, &key)
    }

    pub fn stream_stop(&self) -> CmdResult<()> {
        self.studio()?.stop_stream();
        Ok(())
    }

    pub fn status(&self) -> Option<Status> {
        lock(&self.studio).clone().map(|s| s.status())
    }

    pub fn preview_frame(&self) -> Vec<u8> {
        lock(&self.studio).clone().and_then(|s| s.preview_jpeg()).unwrap_or_default()
    }

    pub fn recordings_dir(&self) -> PathBuf {
        self.get_profile().recording_dir()
    }

    /// Hotkeys and the tray: toggle or trigger, and say what happened in plain words.
    pub fn act(&self, a: Action) -> CmdResult<String> {
        match a {
            Action::Record => {
                if self.status().is_some_and(|s| s.recording.is_some()) {
                    Ok(match self.record_stop()? {
                        Some(p) => format!("Recording saved: {p}"),
                        None => "Recording stopped.".into(),
                    })
                } else {
                    self.record_start().map(|p| format!("Recording to {p}"))
                }
            }
            Action::SaveReplay => {
                if self.status().is_none_or(|s| s.replay.is_none()) {
                    return Err("Turn on the replay buffer first.".into());
                }
                self.replay_save().map(|p| format!("Replay saved: {p}"))
            }
            Action::Stream => {
                if self.status().is_some_and(|s| s.stream != StreamState::Off) {
                    self.stream_stop().map(|_| "Stream stopped.".into())
                } else {
                    self.stream_start().map(|_| "Going live...".into())
                }
            }
            Action::MuteMic => {
                let mut c = lock(&self.audio).channel_settings(ChannelId::Mic);
                c.muted = !c.muted;
                let c = self.set_channel(ChannelId::Mic, c)?;
                Ok(if c.muted { "Microphone muted.".into() } else { "Microphone on.".into() })
            }
        }
    }

    /// Finalises the recording, closes the stream, stops every FFmpeg.
    pub fn shutdown(&self) {
        if let Some(s) = lock(&self.studio).take() {
            s.shutdown();
        }
    }
}

// ---- Tauri commands (thin wrappers; slow work off the window thread) ----

async fn blocking<T: Send + 'static>(app: AppHandle, f: impl FnOnce(&AppState) -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(move || f(&app.state::<AppState>())).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_app_info(st: State<AppState>) -> AppInfo {
    st.app_info()
}
#[tauri::command]
fn get_settings(st: State<AppState>) -> Settings {
    st.get_settings()
}
#[tauri::command]
fn save_settings(app: AppHandle, st: State<AppState>, settings: Settings) -> CmdResult<Settings> {
    let s = st.save_settings(settings)?;
    hotkeys::reregister(&app, &s);
    Ok(s)
}
#[tauri::command]
fn get_profile(st: State<AppState>) -> Profile {
    st.get_profile()
}
#[tauri::command]
async fn save_profile(app: AppHandle, profile: Profile) -> CmdResult<Profile> {
    blocking(app, move |st| st.save_profile(profile)).await
}
#[tauri::command]
fn get_scenes(st: State<AppState>) -> SceneCollection {
    st.get_scenes()
}
#[tauri::command]
async fn save_scenes(app: AppHandle, scenes: SceneCollection) -> CmdResult<SceneCollection> {
    blocking(app, move |st| st.save_scenes(scenes)).await
}
#[tauri::command]
async fn start_studio(app: AppHandle) -> CmdResult<FfmpegStatus> {
    blocking(app, |st| st.start_studio()).await
}
#[tauri::command]
async fn check_ffmpeg(app: AppHandle) -> CmdResult<FfmpegStatus> {
    blocking(app, |st| Ok(st.ffmpeg_status())).await
}
#[tauri::command]
async fn probe_encoders(app: AppHandle) -> CmdResult<ProbeReport> {
    blocking(app, |st| st.probe_encoders()).await
}
#[tauri::command]
async fn list_sources(app: AppHandle) -> CmdResult<SourcesView> {
    blocking(app, |st| Ok(st.sources())).await
}
#[tauri::command]
fn get_meters(st: State<AppState>) -> MeterSnapshot {
    st.meters()
}
#[tauri::command]
fn set_channel(st: State<AppState>, channel: ChannelId, settings: ChannelSettings) -> CmdResult<ChannelSettings> {
    st.set_channel(channel, settings)
}
#[tauri::command]
async fn run_preflight(app: AppHandle, with_stream: bool) -> CmdResult<preflight::Report> {
    blocking(app, move |st| st.preflight(with_stream)).await
}
#[tauri::command]
async fn record_start(app: AppHandle) -> CmdResult<String> {
    blocking(app, |st| st.record_start()).await
}
#[tauri::command]
async fn record_stop(app: AppHandle) -> CmdResult<Option<String>> {
    blocking(app, |st| st.record_stop()).await
}
#[tauri::command]
async fn replay_start(app: AppHandle) -> CmdResult<()> {
    blocking(app, |st| st.replay_start()).await
}
#[tauri::command]
async fn replay_stop(app: AppHandle) -> CmdResult<()> {
    blocking(app, |st| st.replay_stop()).await
}
#[tauri::command]
async fn replay_save(app: AppHandle) -> CmdResult<String> {
    blocking(app, |st| st.replay_save()).await
}
#[tauri::command]
async fn stream_start(app: AppHandle) -> CmdResult<()> {
    blocking(app, |st| st.stream_start()).await
}
#[tauri::command]
async fn stream_stop(app: AppHandle) -> CmdResult<()> {
    blocking(app, |st| st.stream_stop()).await
}
#[tauri::command]
fn get_status(st: State<AppState>) -> Option<Status> {
    st.status()
}
#[tauri::command]
fn get_preview_frame(st: State<AppState>) -> Response {
    Response::new(st.preview_frame())
}
#[tauri::command]
fn set_stream_key(st: State<AppState>, key: String) -> CmdResult<()> {
    st.set_stream_key(&key)
}
#[tauri::command]
fn has_stream_key(st: State<AppState>) -> CmdResult<bool> {
    st.has_stream_key()
}
#[tauri::command]
fn delete_stream_key(st: State<AppState>) -> CmdResult<()> {
    st.delete_stream_key()
}
#[tauri::command]
async fn diagnose_summary() -> CmdResult<DiagnoseSummary> {
    let r = tauri::async_runtime::spawn_blocking(diagnose).await.map_err(|e| e.to_string())?;
    Ok(DiagnoseSummary { ok: r.ok, passed: r.passed(), total: r.checks.len(), text: r.to_text() })
}
#[tauri::command]
fn open_external_url(app: AppHandle, url: String) -> CmdResult<()> {
    let u = check_link(&url)?;
    app.opener().open_url(u, None::<&str>).map_err(|e| format!("Could not open the link: {e}"))
}
#[tauri::command]
fn open_recordings_folder(app: AppHandle, st: State<AppState>) -> CmdResult<()> {
    let dir = st.recordings_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    app.opener().open_path(dir.display().to_string(), None::<&str>).map_err(|e| format!("Could not open the folder: {e}"))
}

/// Windows 11 paints a 1px border round frameless windows in the system accent colour.
/// DWMWA_COLOR_NONE (0xFFFFFFFE) switches it off. Windows 10 ignores the call; there
/// "shadow": false already removes the accent border.
#[cfg(target_os = "windows")]
fn remove_accent_border(win: &tauri::WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE};
    if let Ok(h) = win.hwnd() {
        let none: u32 = DWMWA_COLOR_NONE;
        unsafe {
            DwmSetWindowAttribute(h.0 as _, DWMWA_BORDER_COLOR as _, &none as *const u32 as _, std::mem::size_of::<u32>() as u32);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn remove_accent_border(_win: &tauri::WebviewWindow) {}

fn focus_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

#[derive(Serialize, Clone)]
struct Toast {
    ok: bool,
    text: String,
}

/// Runs a hotkey or tray action and tells the window what happened.
pub(crate) fn perform(app: &AppHandle, a: Action) {
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let r = app2.state::<AppState>().act(a);
        let t = match r {
            Ok(text) => Toast { ok: true, text },
            Err(text) => Toast { ok: false, text },
        };
        let _ = app2.emit("tekstream://toast", t);
    });
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let h = app.handle();
    let show = MenuItem::with_id(h, "show", "Show TekStream", true, None::<&str>)?;
    let rec = MenuItem::with_id(h, "record", "Start / stop recording", true, None::<&str>)?;
    let replay = MenuItem::with_id(h, "replay", "Save replay", true, None::<&str>)?;
    let live = MenuItem::with_id(h, "stream", "Go live / end stream", true, None::<&str>)?;
    let mute = MenuItem::with_id(h, "mute", "Mute / unmute microphone", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(h)?;
    let quit = MenuItem::with_id(h, "quit", "Quit (finishes the recording)", true, None::<&str>)?;
    let menu = Menu::with_items(h, &[&show, &rec, &replay, &live, &mute, &sep, &quit])?;
    let mut tray = TrayIconBuilder::with_id("main").tooltip("TekStream").menu(&menu).show_menu_on_left_click(false);
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.on_menu_event(|app, ev| match ev.id().as_ref() {
        "show" => focus_main(app),
        "record" => perform(app, Action::Record),
        "replay" => perform(app, Action::SaveReplay),
        "stream" => perform(app, Action::Stream),
        "mute" => perform(app, Action::MuteMic),
        "quit" => {
            app.state::<AppState>().shutdown();
            app.exit(0);
        }
        _ => {}
    })
    .on_tray_icon_event(|tray, ev| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
            focus_main(tray.app_handle());
        }
    })
    .build(app)?;
    Ok(())
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app: &AppHandle, _args, _cwd| focus_main(app)))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let data_dir = app.path().app_local_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("TekStream"));
            let keys = tekstream_core::credentials::system_store(&data_dir);
            let st = AppState::new(data_dir, keys, true);
            let settings = st.get_settings();
            app.manage(st);
            if let Some(w) = app.get_webview_window("main") {
                remove_accent_border(&w);
            }
            if let Err(e) = build_tray(app) {
                eprintln!("TekStream: tray icon unavailable: {e}");
            }
            hotkeys::register_on_main(app.handle(), &settings);
            hotkeys::listen(app.handle().clone());
            Ok(())
        })
        .on_window_event(|w, e| {
            if let WindowEvent::CloseRequested { api, .. } = e {
                if w.state::<AppState>().close_to_tray() {
                    api.prevent_close();
                    let _ = w.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_app_info, get_settings, save_settings, get_profile, save_profile, get_scenes, save_scenes,
            start_studio, check_ffmpeg, probe_encoders, list_sources, get_meters, set_channel, run_preflight,
            record_start, record_stop, replay_start, replay_stop, replay_save, stream_start, stream_stop,
            get_status, get_preview_frame, set_stream_key, has_stream_key, delete_stream_key,
            diagnose_summary, open_external_url, open_recordings_folder
        ])
        .build(tauri::generate_context!())
        .expect("error while starting TekStream");
    app.run(|app, ev| {
        if let RunEvent::Exit = ev {
            app.state::<AppState>().shutdown();
        }
    });
}

#[cfg(test)]
mod tests;
