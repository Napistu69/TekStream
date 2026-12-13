//! Reads FFmpeg's "-progress pipe:2" blocks (key=value lines ending in progress=continue/end).
use serde::Serialize;

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub frame: u64,
    pub fps: f64,
    pub bitrate_kbps: f64,
    pub out_time_ms: u64,
    pub drop_frames: u64,
    pub dup_frames: u64,
    pub speed: f64,
    pub total_size: u64,
    pub ended: bool,
}

/// Feed lines one at a time; a finished block comes back when "progress=" arrives.
#[derive(Default)]
pub struct ProgressParser {
    cur: Progress,
}

impl ProgressParser {
    pub fn feed(&mut self, line: &str) -> Option<Progress> {
        let (k, v) = line.trim().split_once('=')?;
        let v = v.trim();
        let num = |s: &str| s.trim_end_matches(['x', 'k']).trim_end_matches("kbits/s").trim().parse::<f64>().unwrap_or(0.0);
        match k.trim() {
            "frame" => self.cur.frame = v.parse().unwrap_or(0),
            "fps" => self.cur.fps = num(v),
            "bitrate" => self.cur.bitrate_kbps = num(v),
            "out_time_us" | "out_time_ms" => self.cur.out_time_ms = v.parse::<u64>().map(|us| us / 1000).unwrap_or(self.cur.out_time_ms),
            "drop_frames" => self.cur.drop_frames = v.parse().unwrap_or(0),
            "dup_frames" => self.cur.dup_frames = v.parse().unwrap_or(0),
            "speed" => self.cur.speed = num(v),
            "total_size" => self.cur.total_size = v.parse().unwrap_or(0),
            "progress" => {
                self.cur.ended = v == "end";
                return Some(self.cur.clone());
            }
            _ => {}
        }
        None
    }
}

/// True for lines that belong to a -progress block (so logs can skip them).
pub fn is_progress_line(line: &str) -> bool {
    const KEYS: [&str; 18] = [
        "frame", "fps", "bitrate", "total_size", "out_time_us", "out_time_ms", "out_time", "dup_frames", "drop_frames", "speed", "progress",
        "stream_0_0_q", "stream_0_1_q", "stream_1_0_q", "stream_0_0_psnr", "aq", "q", "frame_drop",
    ];
    match line.split_once('=') {
        Some((k, _)) => KEYS.contains(&k.trim()) || k.trim().starts_with("stream_"),
        None => false,
    }
}
