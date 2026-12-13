//! Video encoders TekStream may use, and the probe that finds which ones really work here.
//!
//! "Listed by ffmpeg -encoders" is not enough: h264_nvenc is listed on PCs with no NVIDIA card.
//! The probe encodes a few black frames with each candidate and keeps only the ones that succeed.
//! x264 and x265 (GPL) are never offered, even when the user's own FFmpeg has them.
use std::ffi::OsString;
use std::time::Duration;

use serde::Serialize;

use crate::ffmpeg::{self, Ffmpeg};

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncoderInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub codec: Codec,
    pub hardware: bool,
    /// H.264 works on every platform; HEVC and AV1 need Enhanced RTMP (YouTube) or are record-only.
    pub stream_everywhere: bool,
}

/// Probe order. The first H.264 one that works is the automatic choice.
pub const KNOWN: [EncoderInfo; 8] = [
    EncoderInfo { id: "h264_nvenc", label: "NVIDIA NVENC H.264", codec: Codec::H264, hardware: true, stream_everywhere: true },
    EncoderInfo { id: "hevc_nvenc", label: "NVIDIA NVENC HEVC", codec: Codec::Hevc, hardware: true, stream_everywhere: false },
    EncoderInfo { id: "av1_nvenc", label: "NVIDIA NVENC AV1", codec: Codec::Av1, hardware: true, stream_everywhere: false },
    EncoderInfo { id: "h264_qsv", label: "Intel Quick Sync H.264", codec: Codec::H264, hardware: true, stream_everywhere: true },
    EncoderInfo { id: "h264_amf", label: "AMD AMF H.264", codec: Codec::H264, hardware: true, stream_everywhere: true },
    EncoderInfo { id: "h264_mf", label: "Windows Media Foundation H.264", codec: Codec::H264, hardware: true, stream_everywhere: true },
    EncoderInfo { id: "libopenh264", label: "OpenH264 (software)", codec: Codec::H264, hardware: false, stream_everywhere: true },
    EncoderInfo { id: "libsvtav1", label: "SVT-AV1 (software, recording)", codec: Codec::Av1, hardware: false, stream_everywhere: false },
];

/// GPL encoders TekStream never uses.
pub const NEVER: [&str; 4] = ["libx264", "libx264rgb", "libx265", "libxavs2"];

pub fn info(id: &str) -> Option<EncoderInfo> {
    KNOWN.iter().copied().find(|e| e.id == id)
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub id: String,
    pub label: String,
    pub listed: bool,
    pub works: bool,
    pub detail: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    pub results: Vec<ProbeResult>,
    /// The automatic choice (first working entry in KNOWN order, H.264 preferred).
    pub best: Option<String>,
}

impl ProbeReport {
    pub fn working(&self) -> Vec<&str> {
        self.results.iter().filter(|r| r.works).map(|r| r.id.as_str()).collect()
    }
}

/// The automatic pick from a list of working encoder ids: first H.264 in KNOWN order, then
/// anything else that works.
pub fn pick_best(working: &[&str]) -> Option<String> {
    KNOWN
        .iter()
        .find(|e| e.codec == Codec::H264 && working.contains(&e.id))
        .or_else(|| KNOWN.iter().find(|e| working.contains(&e.id)))
        .map(|e| e.id.to_string())
}

/// Pixel format each encoder takes from the CPU side.
pub fn pix_fmt(id: &str) -> &'static str {
    match id {
        "h264_qsv" | "h264_nvenc" | "hevc_nvenc" | "av1_nvenc" | "h264_amf" | "h264_mf" => "nv12",
        _ => "yuv420p",
    }
}

/// Encoder options for live use: constant bitrate, keyframe every keyint_sec, low latency.
pub fn video_args(id: &str, bitrate_kbps: u32, fps: u32, keyint_sec: u32) -> Vec<String> {
    let b = format!("{bitrate_kbps}k");
    let buf = format!("{}k", bitrate_kbps * 2);
    let g = (fps.max(1) * keyint_sec.clamp(1, 10)).to_string();
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut a = s(&["-c:v", id]);
    match id {
        "h264_nvenc" | "hevc_nvenc" | "av1_nvenc" => a.extend(s(&["-preset", "p5", "-tune", "ll", "-rc", "cbr", "-b:v", &b, "-maxrate", &b, "-bufsize", &buf, "-bf", "0"])),
        "h264_qsv" => a.extend(s(&["-preset", "veryfast", "-b:v", &b, "-maxrate", &b, "-bufsize", &buf, "-bf", "0"])),
        "h264_amf" => a.extend(s(&["-usage", "lowlatency", "-quality", "speed", "-rc", "cbr", "-b:v", &b, "-maxrate", &b, "-bufsize", &buf])),
        "h264_mf" => a.extend(s(&["-rate_control", "cbr", "-scenario", "live_streaming", "-b:v", &b])),
        "libopenh264" => a.extend(s(&["-b:v", &b, "-maxrate", &b, "-allow_skip_frames", "1"])),
        "libsvtav1" => a.extend(s(&["-preset", "10", "-b:v", &b, "-svtav1-params", &format!("keyint={g}")])),
        _ => a.extend(s(&["-b:v", &b])),
    }
    a.extend(s(&["-g", &g, "-pix_fmt", pix_fmt(id)]));
    a
}

/// The test encode used by the probe: three small black frames to nowhere.
pub fn probe_args(id: &str) -> Vec<OsString> {
    let mut a = ffmpeg::os(&["-hide_banner", "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=320x240:r=30", "-frames:v", "3"]);
    a.extend(video_args(id, 1000, 30, 2).into_iter().map(OsString::from));
    a.extend(ffmpeg::os(&["-f", "null", "-"]));
    a
}

/// Lists and test-encodes every known encoder. Takes a few seconds the first time.
pub fn probe(ff: &Ffmpeg) -> crate::Result<ProbeReport> {
    let listed = ffmpeg::list_encoders(ff)?;
    let mut results = Vec::new();
    for e in KNOWN {
        let is_listed = listed.iter().any(|l| l == e.id);
        let (works, detail) = if !is_listed {
            (false, "not in this FFmpeg build".to_string())
        } else {
            match ffmpeg::run(&ff.path, &probe_args(e.id), Duration::from_secs(20)) {
                Ok(o) if o.ok() => (true, if e.hardware { "test encode passed on this hardware".into() } else { "test encode passed (CPU)".into() }),
                Ok(o) if o.timed_out => (false, "test encode timed out".into()),
                Ok(o) => (false, first_error(&o.stderr)),
                Err(err) => (false, err),
            }
        };
        results.push(ProbeResult { id: e.id.into(), label: e.label.into(), listed: is_listed, works, detail });
    }
    let working: Vec<&str> = results.iter().filter(|r| r.works).map(|r| r.id.as_str()).collect();
    let best = pick_best(&working);
    Ok(ProbeReport { results, best })
}

fn first_error(stderr: &str) -> String {
    let line = stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("test encode failed");
    let mut s: String = line.chars().take(160).collect();
    if s.is_empty() {
        s = "test encode failed".into();
    }
    s
}
