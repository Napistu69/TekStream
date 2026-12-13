//! FFmpeg command lines for every TekStream job. Pure functions, so every one is unit-tested.
//!
//! - encoder: capture + overlay + mixed sound -> one encode -> FLV on stdout (+ preview JPEG)
//! - recorder: FLV on stdin -> crash-safe MKV or fragmented MP4 (stream copy, no re-encode)
//! - relay: FLV on stdin -> RTMP/RTMPS (stream copy)
//! - remux: finished MKV/FLV -> MP4 (stream copy, seconds)
//! - preview: capture + overlay -> a small JPEG updated a few times a second (when idle)
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audio::PCM_INPUT_ARGS;
use crate::scene::{Corner, Pip, PipSource, RecordFormat};
use crate::sources::{webcam_input_args, VideoSource};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AudioInput {
    /// No sound track.
    None,
    /// TekStream's mixer writes 48 kHz stereo float PCM to the encoder's stdin.
    MixerPipe,
    /// A 440 Hz tone made by FFmpeg (tests and the self-check).
    TestTone,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreviewOut {
    pub path: PathBuf,
    pub width: u32,
    pub fps: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EncoderPlan {
    pub video: VideoSource,
    pub pip: Option<Pip>,
    pub audio: AudioInput,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub keyframe_sec: u32,
    /// A resolved encoder id (not "auto").
    pub encoder: String,
    pub preview: Option<PreviewOut>,
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// True for anything FFmpeg would treat as a network address or special protocol.
/// A Windows drive letter ("C:\\") is fine.
pub fn looks_like_url(x: &str) -> bool {
    if x.contains("://") {
        return true;
    }
    match x.find(':') {
        Some(i) if i >= 2 => x[..i].chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.'),
        _ => false,
    }
}

pub fn check_local(p: &Path) -> crate::Result<String> {
    let t = p.to_string_lossy().into_owned();
    if t.is_empty() || looks_like_url(&t) || t.starts_with('-') {
        return Err(format!("Refused: \"{t}\" is not a file on this computer."));
    }
    Ok(t)
}

fn pip_inputs(pip: &Pip, fps: u32) -> crate::Result<Vec<String>> {
    match &pip.source {
        PipSource::Image { path } => {
            let p = check_local(Path::new(path))?;
            let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if !["png", "jpg", "jpeg", "webp", "bmp"].contains(&ext.as_str()) {
                return Err("The overlay picture must be PNG, JPG, WebP or BMP.".into());
            }
            Ok(s(&["-protocol_whitelist", "file", "-loop", "1", "-framerate", &fps.to_string(), "-i", &p]))
        }
        PipSource::Webcam { id } => webcam_input_args(id),
    }
}

/// The overlay position expression for corner with margin m (W/H = canvas, w/h = overlay).
pub fn overlay_xy(corner: Corner, m: u32) -> (String, String) {
    match corner {
        Corner::TopLeft => (format!("{m}"), format!("{m}")),
        Corner::TopRight => (format!("W-w-{m}"), format!("{m}")),
        Corner::BottomLeft => (format!("{m}"), format!("H-h-{m}")),
        Corner::BottomRight => (format!("W-w-{m}"), format!("H-h-{m}")),
    }
}

/// The video part of the filter graph: scale the source into the canvas (letterboxed), then
/// composite the overlay. Ends at label out.
pub fn video_graph(width: u32, height: u32, fps: u32, pip: Option<&Pip>, out: &str) -> String {
    let (w, h) = (width, height);
    let mut g = format!(
        "[0:v]fps={fps},scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,format=yuv420p[base]"
    );
    match pip.filter(|p| p.enabled) {
        Some(p) => {
            let pw = ((w as u64 * p.scale_pct as u64 / 100) as u32 / 2 * 2).max(16);
            let (x, y) = overlay_xy(p.corner, p.margin_px);
            let a = p.opacity_pct as f32 / 100.0;
            g.push_str(&format!(";[1:v]fps={fps},scale={pw}:-2,format=rgba,colorchannelmixer=aa={a:.2}[pip];[base][pip]overlay=x={x}:y={y}:format=auto:eof_action=repeat[{out}]"));
        }
        None => g.push_str(&format!(";[base]null[{out}]")),
    }
    g
}

/// The encoder command line. stdout carries FLV; stderr carries -progress lines and warnings.
pub fn encoder_args(p: &EncoderPlan) -> crate::Result<Vec<String>> {
    if p.encoder.is_empty() || p.encoder == "auto" {
        return Err("No video encoder chosen yet (run the encoder probe first).".into());
    }
    if crate::encoders::NEVER.contains(&p.encoder.as_str()) {
        return Err(format!("{} is GPL and is never used by TekStream.", p.encoder));
    }
    // -y: the preview JPEG already exists (the idle preview wrote it); never prompt on stdin.
    let mut a = s(&["-hide_banner", "-loglevel", "warning", "-nostats", "-y", "-progress", "pipe:2"]);
    if p.audio != AudioInput::MixerPipe {
        a.push("-nostdin".into());
    }
    a.extend(p.video.input_args(p.fps, (p.width, p.height))?);
    let pip = p.pip.as_ref().filter(|x| x.enabled);
    let mut next_input = 1;
    if let Some(pp) = pip {
        a.extend(pip_inputs(pp, p.fps)?);
        next_input += 1;
    }
    let audio_index = match p.audio {
        AudioInput::None => None,
        AudioInput::MixerPipe => {
            a.extend(PCM_INPUT_ARGS.iter().map(|x| x.to_string()));
            Some(next_input)
        }
        AudioInput::TestTone => {
            a.extend(s(&["-re", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"]));
            Some(next_input)
        }
    };
    let mut graph = video_graph(p.width, p.height, p.fps, pip, "mix");
    match &p.preview {
        Some(pv) => {
            let pw = (pv.width.clamp(160, 1920) / 2) * 2;
            graph.push_str(&format!(";[mix]split=2[vout][pvin];[pvin]fps={},scale={pw}:-2[pv]", pv.fps.clamp(1, 15)));
        }
        None => graph.push_str(";[mix]null[vout]"),
    }
    a.extend(s(&["-filter_complex", &graph, "-map", "[vout]"]));
    if let Some(i) = audio_index {
        a.extend(s(&["-map", &format!("{i}:a")]));
    }
    a.extend(crate::encoders::video_args(&p.encoder, p.video_kbps, p.fps, p.keyframe_sec));
    if audio_index.is_some() {
        a.extend(s(&["-c:a", "aac", "-b:a", &format!("{}k", p.audio_kbps), "-ar", "48000", "-ac", "2"]));
        if p.audio == AudioInput::MixerPipe {
            // Keep sound locked to the capture clock if the PC hiccups.
            a.extend(s(&["-af", "aresample=async=1000"]));
        }
    }
    a.extend(s(&["-f", "flv", "-flvflags", "no_duration_filesize", "pipe:1"]));
    if let Some(pv) = &p.preview {
        let path = check_local(&pv.path)?;
        a.extend(s(&["-map", "[pv]", "-c:v", "mjpeg", "-q:v", "6", "-f", "image2", "-update", "1", "-atomic_writing", "1", &path]));
    }
    Ok(a)
}

/// The idle preview (no encoder running): capture + overlay -> one JPEG rewritten each frame.
pub fn preview_args(video: &VideoSource, pip: Option<&Pip>, canvas: (u32, u32), fps: u32, out: &PreviewOut) -> crate::Result<Vec<String>> {
    let mut a = s(&["-hide_banner", "-loglevel", "error", "-nostdin", "-nostats", "-y"]);
    let pf = out.fps.clamp(1, 15);
    a.extend(video.input_args(if video.is_live() { pf } else { fps }, canvas)?);
    let pip = pip.filter(|x| x.enabled);
    if let Some(p) = pip {
        a.extend(pip_inputs(p, pf)?);
    }
    let pw = (out.width.clamp(160, 1920) / 2) * 2;
    let mut graph = video_graph(canvas.0, canvas.1, pf, pip, "mix");
    graph.push_str(&format!(";[mix]scale={pw}:-2[pv]"));
    let path = check_local(&out.path)?;
    a.extend(s(&["-filter_complex", &graph, "-map", "[pv]", "-c:v", "mjpeg", "-q:v", "6", "-f", "image2", "-update", "1", "-atomic_writing", "1", &path]));
    Ok(a)
}

/// Recorder: FLV from stdin, copied into a crash-safe file.
pub fn recorder_args(out: &Path, format: RecordFormat) -> crate::Result<Vec<String>> {
    let path = check_local(out)?;
    let mut a = s(&["-hide_banner", "-loglevel", "warning", "-nostats", "-protocol_whitelist", "pipe", "-analyzeduration", "500000", "-f", "flv", "-i", "pipe:0", "-map", "0", "-c", "copy", "-flush_packets", "1"]);
    match format {
        RecordFormat::Mkv => a.extend(s(&["-f", "matroska"])),
        RecordFormat::FragmentedMp4 => a.extend(s(&["-movflags", "+frag_keyframe+empty_moov+default_base_moof", "-f", "mp4"])),
    }
    a.extend(s(&["-y", &path]));
    Ok(a)
}

/// Relay: FLV from stdin to an RTMP/RTMPS server (stream copy). url holds the key: never log it.
pub fn relay_args(url: &str) -> crate::Result<Vec<String>> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("rtmp://") || lower.starts_with("rtmps://")) {
        return Err("Only rtmp:// and rtmps:// destinations are allowed.".into());
    }
    let mut a = s(&["-hide_banner", "-loglevel", "warning", "-nostats", "-protocol_whitelist", "pipe", "-analyzeduration", "500000", "-f", "flv", "-i", "pipe:0", "-map", "0", "-c", "copy"]);
    a.extend(s(&["-f", "flv", "-flvflags", "no_duration_filesize", "-rtmp_live", "live", "-rw_timeout", "10000000", "-protocol_whitelist", "tcp,tls,rtmp,rtmps", url]));
    Ok(a)
}

/// Remux any finished file to MP4 (or MKV) by stream copy, into out (a temp name; the caller renames).
pub fn remux_args(input: &Path, out: &Path) -> crate::Result<Vec<String>> {
    let i = check_local(input)?;
    let o = check_local(out)?;
    let mut a = s(&["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-protocol_whitelist", "file", "-i", &i, "-map", "0", "-c", "copy"]);
    let is_mp4 = out.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    if is_mp4 {
        a.extend(s(&["-movflags", "+faststart", "-f", "mp4"]));
    } else {
        a.extend(s(&["-f", "matroska"]));
    }
    a.push(o);
    Ok(a)
}

/// Copies input to the finished name next to it with an mp4 extension, atomically:
/// remux to "<stem>.partial-<pid>.mp4", check it, then rename to "<stem>.mp4".
pub fn remux_to(ff: &Path, input: &Path, target: &Path) -> crate::Result<PathBuf> {
    let tmp = crate::util::partial_beside(target);
    let args = remux_args(input, &tmp)?;
    let os: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    let out = crate::ffmpeg::run(ff, &os, std::time::Duration::from_secs(1800))?;
    if !out.ok() {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Remux failed: {}", out.stderr.lines().next().unwrap_or("FFmpeg reported an error").trim()));
    }
    let size = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        let _ = std::fs::remove_file(&tmp);
        return Err("Remux produced an empty file.".into());
    }
    std::fs::rename(&tmp, target).map_err(|e| format!("Could not save {}: {e}", target.display()))?;
    Ok(target.to_path_buf())
}
