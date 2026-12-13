//! The pre-flight check: everything that could spoil a recording or a stream, checked before
//! you press the button, in plain words.
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::encoders::{self, Codec, ProbeReport};
use crate::ffmpeg::{BuildLicence, Ffmpeg};
use crate::scene::{Pip, PipSource};
use crate::sources::{SourceList, VideoSource};

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    Pass,
    Warn,
    Fail,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub name: String,
    pub level: Level,
    pub detail: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub items: Vec<Item>,
    /// True when nothing failed (warnings are fine).
    pub ok: bool,
    /// The encoder that will be used.
    pub encoder: Option<String>,
}

pub struct StreamInput<'a> {
    pub platform: &'a str,
    pub server: &'a str,
    pub key_present: bool,
}

pub struct Input<'a> {
    pub ffmpeg: Option<&'a Ffmpeg>,
    pub probe: Option<&'a ProbeReport>,
    /// "auto" or an encoder id.
    pub encoder: &'a str,
    pub video: &'a VideoSource,
    pub pip: Option<&'a Pip>,
    pub sources: Option<&'a SourceList>,
    pub webcams: Option<&'a [crate::sources::Webcam]>,
    pub output_dir: &'a Path,
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub stream: Option<StreamInput<'a>>,
}

/// Bytes free needed for a sensible recording: below this is a failure, below 10x a warning.
pub const MIN_FREE: u64 = 1024 * 1024 * 1024;

/// Resolves "auto" (or a chosen id) against the probe.
pub fn resolve_encoder(setting: &str, probe: Option<&ProbeReport>) -> crate::Result<String> {
    let probe = probe.ok_or("The encoders have not been tested yet.")?;
    if setting.is_empty() || setting == "auto" {
        return probe.best.clone().ok_or_else(|| "No working video encoder was found (TekStream tries NVENC, Quick Sync, AMF, Media Foundation, OpenH264 and SVT-AV1).".into());
    }
    if encoders::NEVER.contains(&setting) {
        return Err(format!("{setting} is GPL and is never used by TekStream."));
    }
    match probe.results.iter().find(|r| r.id == setting) {
        Some(r) if r.works => Ok(setting.to_string()),
        Some(r) => Err(format!("{} does not work on this PC: {}", r.label, r.detail)),
        None => Err(format!("{setting} is not an encoder TekStream knows.")),
    }
}

pub fn run(i: &Input) -> Report {
    let mut items = Vec::new();
    let mut push = |name: &str, level: Level, detail: String| items.push(Item { name: name.into(), level, detail });

    match i.ffmpeg {
        Some(ff) => {
            let (lv, note) = match ff.licence {
                BuildLicence::Lgpl => (Level::Pass, "LGPL build".to_string()),
                BuildLicence::Gpl => (Level::Warn, "a GPL build: fine to use on your own PC, but TekStream never ships it and never uses its x264/x265".into()),
                BuildLicence::Nonfree => (Level::Warn, "a non-free build: fine on your own PC, never shipped".into()),
                BuildLicence::Unknown => (Level::Warn, "licence unknown".into()),
            };
            push("FFmpeg", lv, format!("{} at {} ({note})", ff.version, ff.path.display()));
        }
        None => push("FFmpeg", Level::Fail, "FFmpeg was not found. Put ffmpeg.exe next to TekStream, add it to PATH, or set its path in Settings.".into()),
    }

    let mut encoder = None;
    if i.ffmpeg.is_some() {
        match resolve_encoder(i.encoder, i.probe) {
            Ok(id) => {
                let info = encoders::info(&id);
                let hw = info.is_some_and(|e| e.hardware);
                let label = info.map(|e| e.label).unwrap_or("encoder");
                push("Video encoder", if hw { Level::Pass } else { Level::Warn }, if hw { format!("{label} ({id}), on your graphics hardware") } else { format!("{label} ({id}) runs on the CPU; fine for recording, heavy for games") });
                encoder = Some(id);
            }
            Err(e) => push("Video encoder", Level::Fail, e),
        }
    }

    match i.video {
        VideoSource::TestPattern => push("Video source", Level::Warn, "The test pattern is selected (no screen is captured).".into()),
        VideoSource::Monitor { name, x, y, width, height } => {
            let still = i.sources.map(|s| s.monitors.iter().any(|m| m.x == *x && m.y == *y && m.width == *width && m.height == *height));
            match still {
                Some(false) => push("Video source", Level::Fail, format!("{name} ({width}x{height}) is no longer connected. Pick the monitor again.")),
                _ => push("Video source", Level::Pass, format!("{name}, {width}x{height}")),
            }
        }
        VideoSource::Window { hwnd, title } => {
            let found = i.sources.map(|s| s.windows.iter().any(|w| w.hwnd == *hwnd));
            match found {
                Some(false) => push("Video source", Level::Warn, format!("The window \"{title}\" was closed or reopened; TekStream will look for it by its title.")),
                _ => push("Video source", Level::Pass, format!("Window: {title}")),
            }
        }
        VideoSource::X11 { display } => push("Video source", Level::Pass, format!("X11 screen {display}")),
    }

    if let Some(p) = i.pip.filter(|p| p.enabled) {
        match &p.source {
            PipSource::Image { path } => {
                let pb = PathBuf::from(path);
                if pb.is_file() {
                    push("Overlay", Level::Pass, format!("Picture {} at {}% width", pb.file_name().unwrap_or_default().to_string_lossy(), p.scale_pct));
                } else {
                    push("Overlay", Level::Fail, format!("The overlay picture {path} is missing."));
                }
            }
            PipSource::Webcam { id } => match i.webcams {
                Some(list) if !list.iter().any(|w| &w.id == id) => push("Overlay", Level::Fail, format!("Webcam \"{id}\" was not found.")),
                _ => push("Overlay", Level::Pass, format!("Webcam {id} at {}% width", p.scale_pct)),
            },
        }
    }

    match crate::util::check_writable(i.output_dir) {
        Ok(()) => match crate::util::free_space(i.output_dir) {
            Ok(free) => {
                let per_hour = (i.video_kbps as u64 + i.audio_kbps as u64) * 1000 / 8 * 3600;
                let hours = if per_hour > 0 { free as f64 / per_hour as f64 } else { 0.0 };
                let lv = if free < MIN_FREE { Level::Fail } else if free < MIN_FREE * 10 { Level::Warn } else { Level::Pass };
                push("Output folder", lv, format!("{} free in {} (about {:.1} hours at this bitrate)", crate::util::human_bytes(free), i.output_dir.display(), hours));
            }
            Err(e) => push("Output folder", Level::Warn, format!("Writable, but free space is unknown: {e}")),
        },
        Err(e) => push("Output folder", Level::Fail, e),
    }

    if let Some(s) = &i.stream {
        let p = crate::stream::platform(s.platform);
        match crate::stream::validate_server(s.server) {
            Ok(u) => push("Stream server", Level::Pass, crate::stream::redact_urls(&u)),
            Err(e) => push("Stream server", Level::Fail, e),
        }
        if s.key_present {
            push("Stream key", Level::Pass, "Saved in the system key store.".into());
        } else if s.platform == "custom" {
            push("Stream key", Level::Warn, "No key saved (fine if your server needs none).".into());
        } else {
            push("Stream key", Level::Fail, "No stream key saved yet. Paste it in Stream setup.".into());
        }
        if let Some(p) = p {
            if i.video_kbps > p.max_video_kbps {
                push("Bitrate", Level::Warn, format!("{} kbps is above {}'s usual {} kbps; viewers may buffer.", i.video_kbps, p.label, p.max_video_kbps));
            } else {
                push("Bitrate", Level::Pass, format!("{} kbps video + {} kbps sound", i.video_kbps, i.audio_kbps));
            }
            if let Some(id) = &encoder {
                let codec = encoders::info(id).map(|e| e.codec);
                if codec != Some(Codec::H264) && !matches!(p.id, "youtube" | "custom") {
                    push("Stream codec", Level::Fail, format!("{} needs H.264; {id} is {:?}. Pick an H.264 encoder in Settings.", p.label, codec.unwrap_or(Codec::H264)));
                }
            }
        }
    }

    let ok = !items.iter().any(|x| x.level == Level::Fail);
    Report { items, ok, encoder }
}
