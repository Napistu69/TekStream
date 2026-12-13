//! Scenes and profiles as plain, human-readable JSON you can share.
//! Stream keys are never part of these files: a profile only names the credential-store entry
//! ("keyRef"). Unknown fields, including any "streamKey" someone typed in by hand, are dropped
//! when the file is read and never written back.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audio::ChannelSettings;
use crate::sources::VideoSource;

pub const SCENES_FILE: &str = "scenes.tekstream.json";
pub const PROFILE_FILE: &str = "profile.tekstream.json";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PipSource {
    /// A PNG, JPG or WebP picture (a logo, a frame, a "be right back" card).
    Image { path: String },
    /// A webcam (DirectShow name on Windows, /dev/videoN on Linux).
    Webcam { id: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Pip {
    pub enabled: bool,
    pub source: PipSource,
    pub corner: Corner,
    /// Overlay width as a percent of the canvas width (5 to 60).
    pub scale_pct: u32,
    /// 10 to 100.
    pub opacity_pct: u32,
    /// Gap from the canvas edge, in canvas pixels.
    pub margin_px: u32,
}

impl Pip {
    pub fn normalized(mut self) -> Pip {
        self.scale_pct = self.scale_pct.clamp(5, 60);
        self.opacity_pct = self.opacity_pct.clamp(10, 100);
        self.margin_px = self.margin_px.min(400);
        self
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Scene {
    pub name: String,
    pub video: VideoSource,
    pub pip: Option<Pip>,
}

impl Default for Scene {
    fn default() -> Self {
        Scene { name: "Main".into(), video: VideoSource::TestPattern, pip: None }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct SceneCollection {
    pub version: u32,
    pub scenes: Vec<Scene>,
    pub active: usize,
}

impl Default for SceneCollection {
    fn default() -> Self {
        SceneCollection { version: FORMAT_VERSION, scenes: vec![Scene::default()], active: 0 }
    }
}

impl SceneCollection {
    pub fn normalized(mut self) -> SceneCollection {
        self.version = FORMAT_VERSION;
        if self.scenes.is_empty() {
            self.scenes.push(Scene::default());
        }
        for s in &mut self.scenes {
            s.pip = s.pip.take().map(Pip::normalized);
            if s.name.trim().is_empty() {
                s.name = "Scene".into();
            }
        }
        if self.active >= self.scenes.len() {
            self.active = 0;
        }
        self
    }

    pub fn active_scene(&self) -> &Scene {
        &self.scenes[self.active.min(self.scenes.len() - 1)]
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RecordFormat {
    /// Matroska: survives crashes and power cuts; remuxed to MP4 on stop if asked.
    Mkv,
    /// Fragmented MP4: also crash-safe, plays in most apps as it is.
    FragmentedMp4,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct OutputSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_kbps: u32,
    pub audio_kbps: u32,
    /// "auto" (best working encoder) or an encoder id such as "h264_nvenc".
    pub encoder: String,
    pub keyframe_sec: u32,
}

impl Default for OutputSettings {
    fn default() -> Self {
        OutputSettings { width: 1920, height: 1080, fps: 60, video_kbps: 6000, audio_kbps: 160, encoder: "auto".into(), keyframe_sec: 2 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct RecordingSettings {
    pub format: RecordFormat,
    /// Empty = Videos/TekStream.
    pub folder: String,
    pub remux_to_mp4: bool,
    /// Keep the .mkv after a successful remux.
    pub keep_original: bool,
}

impl Default for RecordingSettings {
    fn default() -> Self {
        RecordingSettings { format: RecordFormat::Mkv, folder: String::new(), remux_to_mp4: true, keep_original: false }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ReplaySettings {
    pub seconds: u32,
    /// "mp4" or "mkv".
    pub container: String,
}

impl Default for ReplaySettings {
    fn default() -> Self {
        ReplaySettings { seconds: 30, container: "mp4".into() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct StreamSettings {
    pub platform: String,
    pub server: String,
    /// The credential-store entry holding the key. Never the key itself.
    pub key_ref: String,
}

impl Default for StreamSettings {
    fn default() -> Self {
        StreamSettings { platform: "twitch".into(), server: "rtmp://live.twitch.tv/app".into(), key_ref: crate::credentials::target_name("default") }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct AudioSettings {
    /// "default", a device name, or "" for none.
    pub mic_device: String,
    pub desktop_device: String,
    pub mic: ChannelSettings,
    pub desktop: ChannelSettings,
}

impl Default for AudioSettings {
    fn default() -> Self {
        AudioSettings { mic_device: "default".into(), desktop_device: "default".into(), mic: ChannelSettings { noise_suppression: true, ..Default::default() }, desktop: ChannelSettings::default() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Profile {
    pub version: u32,
    pub name: String,
    pub output: OutputSettings,
    pub recording: RecordingSettings,
    pub replay: ReplaySettings,
    pub stream: StreamSettings,
    pub audio: AudioSettings,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            version: FORMAT_VERSION,
            name: "default".into(),
            output: OutputSettings::default(),
            recording: RecordingSettings::default(),
            replay: ReplaySettings::default(),
            stream: StreamSettings::default(),
            audio: AudioSettings::default(),
        }
    }
}

pub const RESOLUTIONS: [(u32, u32); 6] = [(3840, 2160), (2560, 1440), (1920, 1080), (1600, 900), (1280, 720), (854, 480)];
pub const FPS: [u32; 4] = [24, 30, 50, 60];

impl Profile {
    pub fn normalized(mut self) -> Profile {
        let d = Profile::default();
        self.version = FORMAT_VERSION;
        let o = &mut self.output;
        // Even sizes only (H.264 needs them), within 160..7680.
        o.width = (o.width.clamp(160, 7680) / 2) * 2;
        o.height = (o.height.clamp(90, 4320) / 2) * 2;
        o.fps = o.fps.clamp(10, 120);
        o.video_kbps = o.video_kbps.clamp(300, 100_000);
        o.audio_kbps = o.audio_kbps.clamp(64, 320);
        o.keyframe_sec = o.keyframe_sec.clamp(1, 10);
        if o.encoder.trim().is_empty() || crate::encoders::NEVER.contains(&o.encoder.as_str()) {
            o.encoder = "auto".into();
        }
        if !crate::replay::LENGTHS.contains(&self.replay.seconds) {
            self.replay.seconds = d.replay.seconds;
        }
        if self.replay.container != "mkv" {
            self.replay.container = "mp4".into();
        }
        if crate::stream::platform(&self.stream.platform).is_none() {
            self.stream.platform = "custom".into();
        }
        self.stream.server = self.stream.server.trim().to_string();
        if self.name.trim().is_empty() {
            self.name = "default".into();
        }
        self.stream.key_ref = crate::credentials::target_name(&self.name);
        self.audio.mic = self.audio.mic.normalized();
        self.audio.desktop = self.audio.desktop.normalized();
        self
    }

    /// The folder recordings go to.
    pub fn recording_dir(&self) -> PathBuf {
        if !self.recording.folder.trim().is_empty() {
            return PathBuf::from(self.recording.folder.trim());
        }
        default_video_dir()
    }
}

/// Videos/TekStream in the user's home, or the temp folder if there is no home.
pub fn default_video_dir() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    match home {
        Some(h) => h.join("Videos").join("TekStream"),
        None => std::env::temp_dir().join("TekStream"),
    }
}

/// Pretty JSON for value, refusing to produce it if any known secret would appear in it.
pub fn to_json_checked<T: Serialize>(value: &T, secrets: &[&str]) -> crate::Result<String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    for s in secrets {
        let s = s.trim();
        if s.len() >= 4 && text.contains(s) {
            return Err("Refused to save: a stream key would have been written to a settings file.".into());
        }
    }
    Ok(text)
}

pub fn load_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<T>(&s).ok()).unwrap_or_default()
}

pub fn save_json<T: Serialize>(path: &Path, value: &T, secrets: &[&str]) -> crate::Result<()> {
    let text = to_json_checked(value, secrets)?;
    crate::util::atomic_write(path, text.as_bytes())
}
