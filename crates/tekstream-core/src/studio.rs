//! The process supervisor and packet hub: one encoder, many independent outputs.
//!
//!   capture + overlay + mixer PCM --> [encoder ffmpeg] --FLV--> TekStream hub
//!        hub --> recorder ffmpeg  (lossless queue: waits rather than drops)
//!        hub --> relay ffmpeg     (lossy queue: drops to the next keyframe, reconnects with backoff)
//!        hub --> replay ring      (in memory, last N seconds from a keyframe)
//!
//! Outputs start and stop on their own: a stream can reconnect, or a recording can start and
//! stop, without touching the others. The encoder runs while at least one output is on.
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::audio::AudioEngine;
use crate::flv::{Demuxer, JoinGate, Tag};
use crate::pipeline::{self, AudioInput, EncoderPlan, PreviewOut};
use crate::progress::{is_progress_line, Progress, ProgressParser};
use crate::replay::ReplayRing;
use crate::scene::RecordFormat;
use crate::stream::{backoff, Redactor, STABLE_AFTER};
use crate::proc_tree::ManagedChild;
use crate::util;

#[derive(Clone, Debug, PartialEq)]
pub struct StudioPlan {
    pub encoder: EncoderPlan,
    pub record_format: RecordFormat,
    pub record_dir: PathBuf,
    pub remux_to_mp4: bool,
    pub keep_original: bool,
    pub replay_seconds: u32,
    /// "mp4" or "mkv".
    pub replay_container: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum StreamState {
    Off,
    Connecting { attempt: u32 },
    Live { since_s: f64 },
    Reconnecting { attempt: u32, retry_in_s: f64 },
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStatus {
    pub path: String,
    pub elapsed_s: f64,
    pub bytes: u64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReplayStatus {
    pub seconds: u32,
    pub held_s: f64,
    pub bytes: u64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub at_s: f64,
    pub level: String,
    pub text: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// "IDLE", or any of "REC", "LIVE", "REPLAY".
    pub badges: Vec<String>,
    pub encoder_running: bool,
    pub encoder: Option<String>,
    pub recording: Option<RecordingStatus>,
    pub replay: Option<ReplayStatus>,
    pub stream: StreamState,
    pub stream_reconnects: u32,
    pub progress: Progress,
    pub saved: Vec<String>,
    pub log: Vec<LogLine>,
    pub preview_running: bool,
}

struct Slot {
    id: u64,
    gate: JoinGate,
    tx: SyncSender<Vec<u8>>,
    lossless: bool,
}

#[derive(Default)]
struct Hub {
    demux: Demuxer,
    /// Media tags since the latest video keyframe, so a new output can begin with the picture
    /// group already in progress (a recording then starts when you pressed, not up to 2 s later).
    gop: Vec<Tag>,
    slots: Vec<Slot>,
    ring: Option<ReplayRing>,
    has_video: bool,
    bytes_in: u64,
}

impl Hub {
    fn ingest(&mut self, chunk: &[u8]) -> crate::Result<()> {
        let tags = self.demux.feed(chunk)?;
        self.bytes_in += chunk.len() as u64;
        for tag in tags {
            self.route(&tag);
        }
        Ok(())
    }

    fn route(&mut self, tag: &Tag) {
        if tag.kind != crate::flv::TAG_SCRIPT && !tag.is_sequence_header() {
            if tag.is_keyframe() {
                self.gop.clear();
            }
            if !self.gop.is_empty() || tag.is_keyframe() {
                self.gop.push(tag.clone());
            }
            if self.gop.len() > 4000 {
                self.gop.clear();
            }
        }
        if let Some(r) = self.ring.as_mut() {
            r.push(tag.clone(), self.has_video);
        }
        let demux = &self.demux;
        let has_video = self.has_video;
        self.slots.retain_mut(|s| {
            let bytes = s.gate.admit(demux, tag, has_video);
            if bytes.is_empty() {
                return true;
            }
            if s.lossless {
                // Wait up to 3 s for a slow disk, then give up on this packet run.
                let mut item = bytes;
                let start = Instant::now();
                loop {
                    match s.tx.try_send(item) {
                        Ok(()) => return true,
                        Err(TrySendError::Disconnected(_)) => return false,
                        Err(TrySendError::Full(back)) => {
                            if start.elapsed() > Duration::from_secs(3) {
                                s.gate.dropped();
                                return true;
                            }
                            item = back;
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                }
            }
            match s.tx.try_send(bytes) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) => {
                    s.gate.dropped();
                    true
                }
                Err(TrySendError::Disconnected(_)) => false,
            }
        });
    }
}

/// Feeds a child's stdin from a queue on its own thread; closing the queue closes stdin.
fn spawn_writer(mut stdin: ChildStdin, rx: Receiver<Vec<u8>>, name: &str) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            while let Ok(b) = rx.recv() {
                if stdin.write_all(&b).is_err() {
                    break;
                }
            }
            let _ = stdin.flush();
        })
        .ok()
}

/// Collects a child's stderr: progress blocks go to on_progress, other lines to the tail.
fn spawn_stderr(mut err: impl Read + Send + 'static, tail: Arc<Mutex<VecDeque<String>>>, on_progress: Option<Arc<Mutex<Progress>>>, live_flag: Option<Arc<AtomicBool>>) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("tekstream-ffmpeg-log".into())
        .spawn(move || {
            let mut parser = ProgressParser::default();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = match err.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&chunk[..n]);
                while let Some(i) = buf.iter().position(|b| *b == b'\n' || *b == b'\r') {
                    let line = String::from_utf8_lossy(&buf[..i]).trim().to_string();
                    buf.drain(..=i);
                    if line.is_empty() {
                        continue;
                    }
                    if is_progress_line(&line) {
                        if let Some(p) = parser.feed(&line) {
                            if let Some(lf) = &live_flag {
                                lf.store(true, Ordering::Relaxed);
                            }
                            if let Some(t) = &on_progress {
                                *t.lock().unwrap_or_else(|x| x.into_inner()) = p;
                            }
                        }
                        continue;
                    }
                    let mut t = tail.lock().unwrap_or_else(|x| x.into_inner());
                    t.push_back(line);
                    while t.len() > 40 {
                        t.pop_front();
                    }
                }
            }
        })
        .ok()
}

fn kill_after(child: &mut ManagedChild, wait: Duration) -> Option<std::process::ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return Some(s),
            Ok(None) if start.elapsed() > wait => {
                let _ = child.kill();
                return child.wait().ok();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return None,
        }
    }
}

struct EncoderProc {
    child: ManagedChild,
    id: String,
    threads: Vec<JoinHandle<()>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    started: Instant,
}

struct Recording {
    path: PathBuf,
    format: RecordFormat,
    slot: u64,
    child: ManagedChild,
    writer: Option<JoinHandle<()>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    started: Instant,
}

struct StreamCtl {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct Inner {
    plan: Option<StudioPlan>,
    encoder: Option<EncoderProc>,
    recording: Option<Recording>,
    stream: Option<StreamCtl>,
    replay_on: bool,
    preview: Option<PreviewOut>,
    idle_preview: Option<ManagedChild>,
}

struct Shared {
    hub: Mutex<Hub>,
    progress: Arc<Mutex<Progress>>,
    stream_state: Mutex<StreamState>,
    stream_reconnects: AtomicU64,
    redactor: Mutex<Redactor>,
    log: Mutex<VecDeque<LogLine>>,
    saved: Mutex<VecDeque<String>>,
    born: Instant,
    next_slot: AtomicU64,
}

impl Shared {
    fn log(&self, level: &str, text: &str) {
        let text = self.redactor.lock().map(|r| r.redact(text)).unwrap_or_else(|_| crate::stream::redact_urls(text));
        let mut l = self.log.lock().unwrap_or_else(|x| x.into_inner());
        l.push_back(LogLine { at_s: self.born.elapsed().as_secs_f64(), level: level.into(), text });
        while l.len() > 200 {
            l.pop_front();
        }
    }

    fn saved(&self, p: &Path) {
        let mut s = self.saved.lock().unwrap_or_else(|x| x.into_inner());
        s.push_front(p.display().to_string());
        s.truncate(20);
    }

    fn add_slot(&self, tx: SyncSender<Vec<u8>>, lossless: bool) -> u64 {
        let id = self.next_slot.fetch_add(1, Ordering::Relaxed) + 1;
        let mut hub = self.hub.lock().unwrap_or_else(|x| x.into_inner());
        let mut gate = JoinGate::new();
        // Start with the picture group in progress, if the encoder is already running.
        if let (Some(h), true) = (hub.demux.header(), hub.gop.first().is_some_and(|t| t.is_keyframe())) {
            let mut first = h.to_vec();
            for t in hub.demux.startup_tags() {
                first.extend_from_slice(&t.bytes);
            }
            for t in &hub.gop {
                first.extend_from_slice(&t.bytes);
            }
            if tx.try_send(first).is_ok() {
                gate.mark_started();
            }
        }
        hub.slots.push(Slot { id, gate, tx, lossless });
        id
    }

    fn remove_slot(&self, id: u64) {
        self.hub.lock().unwrap_or_else(|x| x.into_inner()).slots.retain(|s| s.id != id);
    }
}

/// The running studio. Cheap to share behind an Arc; every method takes &self.
pub struct Studio {
    ffmpeg: PathBuf,
    audio: Option<Arc<Mutex<AudioEngine>>>,
    inner: Mutex<Inner>,
    shared: Arc<Shared>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|x| x.into_inner())
}

impl Studio {
    pub fn new(ffmpeg: PathBuf, audio: Option<Arc<Mutex<AudioEngine>>>) -> Studio {
        Studio {
            ffmpeg,
            audio,
            inner: Mutex::new(Inner { plan: None, encoder: None, recording: None, stream: None, replay_on: false, preview: None, idle_preview: None }),
            shared: Arc::new(Shared {
                hub: Mutex::new(Hub::default()),
                progress: Arc::new(Mutex::new(Progress::default())),
                stream_state: Mutex::new(StreamState::Off),
                stream_reconnects: AtomicU64::new(0),
                redactor: Mutex::new(Redactor::new()),
                log: Mutex::new(VecDeque::new()),
                saved: Mutex::new(VecDeque::new()),
                born: Instant::now(),
                next_slot: AtomicU64::new(0),
            }),
        }
    }

    pub fn ffmpeg(&self) -> &Path {
        &self.ffmpeg
    }

    pub fn log(&self, level: &str, text: &str) {
        self.shared.log(level, text);
    }

    /// Sets what to capture and how to encode. Refused while an output is running, because the
    /// encoder would have to restart (which would cut a livestream).
    pub fn set_plan(&self, plan: StudioPlan) -> crate::Result<()> {
        let mut g = lock(&self.inner);
        self.reap(&mut g);
        if g.encoder.is_some() {
            if g.plan.as_ref() == Some(&plan) {
                return Ok(());
            }
            return Err("Stop recording, streaming and the replay buffer before changing sources or encoder settings.".into());
        }
        g.plan = Some(plan);
        self.restart_idle_preview(&mut g);
        Ok(())
    }

    pub fn plan(&self) -> Option<StudioPlan> {
        lock(&self.inner).plan.clone()
    }

    /// Turns the live preview on (Some) or off (None).
    pub fn set_preview(&self, out: Option<PreviewOut>) {
        let mut g = lock(&self.inner);
        g.preview = out;
        self.restart_idle_preview(&mut g);
    }

    /// The newest preview picture (a whole JPEG), if there is one.
    pub fn preview_jpeg(&self) -> Option<Vec<u8>> {
        let path = lock(&self.inner).preview.as_ref().map(|p| p.path.clone())?;
        let b = std::fs::read(path).ok()?;
        (b.len() > 4 && b[0] == 0xFF && b[1] == 0xD8 && b[b.len() - 2] == 0xFF && b[b.len() - 1] == 0xD9).then_some(b)
    }

    fn restart_idle_preview(&self, g: &mut Inner) {
        if let Some(mut c) = g.idle_preview.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if g.encoder.is_some() {
            return;
        }
        let (Some(plan), Some(pv)) = (g.plan.as_ref(), g.preview.as_ref()) else { return };
        let e = &plan.encoder;
        match pipeline::preview_args(&e.video, e.pip.as_ref(), (e.width, e.height), e.fps, pv) {
            Ok(args) => match ManagedChild::spawn(crate::ffmpeg::command(&self.ffmpeg).args(&args).stdout(Stdio::null()).stderr(Stdio::null())) {
                Ok(c) => g.idle_preview = Some(c),
                Err(err) => self.shared.log("error", &format!("Preview could not start: {err}")),
            },
            Err(err) => self.shared.log("warn", &format!("Preview: {err}")),
        }
    }

    fn ensure_encoder(&self, g: &mut Inner) -> crate::Result<()> {
        self.reap(g);
        if g.encoder.is_some() {
            return Ok(());
        }
        let plan = g.plan.clone().ok_or("Choose a source first.")?;
        let mut ep = plan.encoder.clone();
        ep.preview = g.preview.clone();
        let args = pipeline::encoder_args(&ep)?;
        if let Some(mut c) = g.idle_preview.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        {
            let mut hub = lock(&self.shared.hub);
            *hub = Hub { has_video: true, ..Hub::default() };
            if g.replay_on {
                hub.ring = Some(ReplayRing::new(plan.replay_seconds));
            }
        }
        *lock(&self.shared.progress) = Progress::default();
        let pipe_audio = ep.audio == AudioInput::MixerPipe;
        let mut cmd = crate::ffmpeg::command(&self.ffmpeg);
        cmd.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
        if pipe_audio {
            cmd.stdin(Stdio::piped());
        }
        let mut child = ManagedChild::spawn(&mut cmd).map_err(|e| format!("Could not start FFmpeg ({}): {e}", self.ffmpeg.display()))?;
        let mut threads = Vec::new();
        if pipe_audio {
            let stdin = child.stdin.take().ok_or("no stdin")?;
            let rx = match &self.audio {
                Some(a) => lock(a).tap(),
                None => silence_source(),
            };
            if let Some(t) = spawn_writer(stdin, rx, "tekstream-pcm") {
                threads.push(t);
            }
        }
        let mut stdout = child.stdout.take().ok_or("no stdout")?;
        let shared = self.shared.clone();
        if let Some(t) = std::thread::Builder::new()
            .name("tekstream-hub".into())
            .spawn(move || {
                let mut buf = vec![0u8; 256 * 1024];
                loop {
                    match stdout.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let r = lock(&shared.hub).ingest(&buf[..n]);
                            if let Err(e) = r {
                                shared.log("error", &format!("Encoder output: {e}"));
                                break;
                            }
                        }
                    }
                }
            })
            .ok()
        {
            threads.push(t);
        }
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(t) = spawn_stderr(child.stderr.take().ok_or("no stderr")?, stderr.clone(), Some(self.shared.progress.clone()), None) {
            threads.push(t);
        }
        self.shared.log("info", &format!("Encoder started: {} {}x{} {} fps, {} kbps", ep.encoder, ep.width, ep.height, ep.fps, ep.video_kbps));
        self.shared.log("debug", &format!("ffmpeg {}", quote_args(&args)));
        g.encoder = Some(EncoderProc { child, id: ep.encoder.clone(), threads, stderr, started: Instant::now() });
        Ok(())
    }

    /// If the encoder died on its own, close every output cleanly and say why.
    fn reap(&self, g: &mut Inner) {
        let died = match g.encoder.as_mut() {
            Some(e) => match e.child.try_wait() {
                Ok(Some(st)) => Some((st, e.stderr.clone())),
                _ => None,
            },
            None => None,
        };
        if let Some((st, tail)) = died {
            let why = lock(&tail).iter().rev().find(|l| !l.is_empty()).cloned().unwrap_or_default();
            self.shared.log("error", &format!("The encoder stopped ({st}). {why}"));
            self.stop_recording_locked(g);
            self.stop_stream_locked(g);
            g.replay_on = false;
            self.stop_encoder_locked(g);
        }
    }

    fn stop_encoder_locked(&self, g: &mut Inner) {
        if let Some(mut e) = g.encoder.take() {
            if let Some(a) = &self.audio {
                lock(a).untap();
            }
            let _ = e.child.kill();
            let _ = e.child.wait();
            for t in e.threads.drain(..) {
                let _ = t.join();
            }
            {
                let mut hub = lock(&self.shared.hub);
                hub.slots.clear();
                hub.ring = None;
            }
            self.shared.log("info", &format!("Encoder stopped after {}", util::clock(e.started.elapsed().as_secs_f64())));
        }
        self.restart_idle_preview(g);
    }

    fn maybe_stop_encoder(&self, g: &mut Inner) {
        if g.recording.is_none() && g.stream.is_none() && !g.replay_on {
            self.stop_encoder_locked(g);
        }
    }

    // ---------- recording ----------

    pub fn start_recording(&self) -> crate::Result<PathBuf> {
        let mut g = lock(&self.inner);
        if g.recording.is_some() {
            return Err("Already recording.".into());
        }
        let plan = g.plan.clone().ok_or("Choose a source first.")?;
        util::check_writable(&plan.record_dir)?;
        let ext = match plan.record_format {
            RecordFormat::Mkv => "mkv",
            RecordFormat::FragmentedMp4 => "mp4",
        };
        let path = util::unique_path(&plan.record_dir, &util::timestamp_stem("TekStream"), ext);
        self.ensure_encoder(&mut g)?;
        let args = pipeline::recorder_args(&path, plan.record_format)?;
        let mut child = ManagedChild::spawn(crate::ffmpeg::command(&self.ffmpeg).args(&args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()))
            .map_err(|e| format!("Could not start the recorder: {e}"))?;
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(1024);
        let writer = spawn_writer(child.stdin.take().ok_or("no stdin")?, rx, "tekstream-rec");
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        spawn_stderr(child.stderr.take().ok_or("no stderr")?, stderr.clone(), None, None);
        let slot = self.shared.add_slot(tx, true);
        self.shared.log("info", &format!("Recording to {}", path.display()));
        g.recording = Some(Recording { path: path.clone(), format: plan.record_format, slot, child, writer, stderr, started: Instant::now() });
        Ok(path)
    }

    fn stop_recording_locked(&self, g: &mut Inner) -> Option<PathBuf> {
        let mut r = g.recording.take()?;
        self.shared.remove_slot(r.slot);
        if let Some(w) = r.writer.take() {
            let _ = w.join();
        }
        let st = kill_after(&mut r.child, Duration::from_secs(15));
        let ok = st.is_some_and(|s| s.success());
        let size = std::fs::metadata(&r.path).map(|m| m.len()).unwrap_or(0);
        if !ok || size == 0 {
            let why = lock(&r.stderr).back().cloned().unwrap_or_default();
            self.shared.log("error", &format!("The recorder did not finish cleanly ({}). {why}", st.map(|s| s.to_string()).unwrap_or_default()));
            if size == 0 {
                return None;
            }
        }
        self.shared.log("info", &format!("Recording saved: {} ({}, {})", r.path.display(), util::clock(r.started.elapsed().as_secs_f64()), util::human_bytes(size)));
        let plan = g.plan.clone();
        let remux = plan.as_ref().is_some_and(|p| p.remux_to_mp4) && r.format == RecordFormat::Mkv;
        if remux {
            let keep = plan.as_ref().is_some_and(|p| p.keep_original);
            let (ff, src, shared) = (self.ffmpeg.clone(), r.path.clone(), self.shared.clone());
            let target = util::unique_path(src.parent().unwrap_or(Path::new(".")), &src.file_stem().unwrap_or_default().to_string_lossy(), "mp4");
            let t2 = target.clone();
            std::thread::spawn(move || match pipeline::remux_to(&ff, &src, &t2) {
                Ok(p) => {
                    shared.log("info", &format!("Remuxed to {}", p.display()));
                    shared.saved(&p);
                    if !keep {
                        let _ = std::fs::remove_file(&src);
                    } else {
                        shared.saved(&src);
                    }
                }
                Err(e) => {
                    shared.log("error", &format!("{e} The MKV is kept: {}", src.display()));
                    shared.saved(&src);
                }
            });
            return Some(target);
        }
        self.shared.saved(&r.path);
        Some(r.path)
    }

    /// Stops recording. Returns the final file (the MP4 name if a remux was started).
    pub fn stop_recording(&self) -> Option<PathBuf> {
        let mut g = lock(&self.inner);
        let p = self.stop_recording_locked(&mut g);
        self.maybe_stop_encoder(&mut g);
        p
    }

    // ---------- replay buffer ----------

    pub fn start_replay(&self) -> crate::Result<()> {
        let mut g = lock(&self.inner);
        if g.replay_on {
            return Ok(());
        }
        let secs = g.plan.as_ref().ok_or("Choose a source first.")?.replay_seconds;
        g.replay_on = true;
        if let Err(e) = self.ensure_encoder(&mut g) {
            g.replay_on = false;
            return Err(e);
        }
        let mut hub = lock(&self.shared.hub);
        if hub.ring.is_none() {
            hub.ring = Some(ReplayRing::new(secs));
        }
        drop(hub);
        self.shared.log("info", &format!("Replay buffer on ({secs} s)"));
        Ok(())
    }

    pub fn stop_replay(&self) {
        let mut g = lock(&self.inner);
        if !g.replay_on {
            return;
        }
        g.replay_on = false;
        lock(&self.shared.hub).ring = None;
        self.shared.log("info", "Replay buffer off");
        self.maybe_stop_encoder(&mut g);
    }

    /// Writes the replay buffer to a new file (stream copy, so it takes about a second).
    pub fn save_replay(&self) -> crate::Result<PathBuf> {
        let (plan, header, startup, tags) = {
            let g = lock(&self.inner);
            if !g.replay_on {
                return Err("Turn the replay buffer on first.".into());
            }
            let plan = g.plan.clone().ok_or("No source")?;
            let hub = lock(&self.shared.hub);
            let ring = hub.ring.as_ref().ok_or("The replay buffer is empty.")?;
            let header = hub.demux.header().ok_or("The replay buffer is still filling.")?.to_vec();
            (plan, header, hub.demux.startup_tags().to_vec(), ring.snapshot())
        };
        if tags.len() < 2 {
            return Err("The replay buffer is still filling.".into());
        }
        save_clip(&self.ffmpeg, &plan.record_dir, &plan.replay_container, &header, &startup, &tags).inspect(|p| {
            self.shared.log("info", &format!("Replay saved: {}", p.display()));
            self.shared.saved(p);
        })
    }

    // ---------- livestream ----------

    /// Goes live to url (server + key). The key is added to the redactor first.
    pub fn start_stream(&self, url: &str, key: &str) -> crate::Result<()> {
        let mut g = lock(&self.inner);
        if g.stream.is_some() {
            return Err("Already streaming.".into());
        }
        lock(&self.shared.redactor).add(key);
        self.ensure_encoder(&mut g)?;
        let args = pipeline::relay_args(url)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (ff, shared, st) = (self.ffmpeg.clone(), self.shared.clone(), stop.clone());
        *lock(&shared.stream_state) = StreamState::Connecting { attempt: 0 };
        shared.stream_reconnects.store(0, Ordering::Relaxed);
        let thread = std::thread::Builder::new().name("tekstream-stream".into()).spawn(move || stream_supervisor(ff, args, shared, st)).ok();
        self.shared.log("info", &format!("Going live to {url}"));
        g.stream = Some(StreamCtl { stop, thread });
        Ok(())
    }

    fn stop_stream_locked(&self, g: &mut Inner) {
        if let Some(mut s) = g.stream.take() {
            s.stop.store(true, Ordering::Relaxed);
            if let Some(t) = s.thread.take() {
                let _ = t.join();
            }
            *lock(&self.shared.stream_state) = StreamState::Off;
            self.shared.log("info", "Stream ended");
        }
    }

    pub fn stop_stream(&self) {
        let mut g = lock(&self.inner);
        self.stop_stream_locked(&mut g);
        self.maybe_stop_encoder(&mut g);
    }

    // ---------- status ----------

    pub fn status(&self) -> Status {
        let mut g = lock(&self.inner);
        self.reap(&mut g);
        let mut badges = Vec::new();
        let recording = g.recording.as_ref().map(|r| RecordingStatus {
            path: r.path.display().to_string(),
            elapsed_s: r.started.elapsed().as_secs_f64(),
            bytes: std::fs::metadata(&r.path).map(|m| m.len()).unwrap_or(0),
        });
        if recording.is_some() {
            badges.push("REC".to_string());
        }
        let stream = lock(&self.shared.stream_state).clone();
        if g.stream.is_some() {
            badges.push("LIVE".to_string());
        }
        let replay = if g.replay_on {
            badges.push("REPLAY".to_string());
            let hub = lock(&self.shared.hub);
            hub.ring.as_ref().map(|r| ReplayStatus { seconds: r.seconds(), held_s: r.held_seconds(), bytes: r.bytes() as u64 })
        } else {
            None
        };
        if badges.is_empty() {
            badges.push("IDLE".to_string());
        }
        let preview_running = g.encoder.is_some() && g.preview.is_some() || g.idle_preview.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        Status {
            badges,
            encoder_running: g.encoder.is_some(),
            encoder: g.encoder.as_ref().map(|e| e.id.clone()),
            recording,
            replay,
            stream,
            stream_reconnects: self.shared.stream_reconnects.load(Ordering::Relaxed) as u32,
            progress: lock(&self.shared.progress).clone(),
            saved: lock(&self.shared.saved).iter().cloned().collect(),
            log: lock(&self.shared.log).iter().rev().take(60).cloned().collect(),
            preview_running,
        }
    }

    /// Stops everything (recording is finalised, the stream is closed, preview is stopped).
    pub fn shutdown(&self) {
        let mut g = lock(&self.inner);
        self.stop_recording_locked(&mut g);
        self.stop_stream_locked(&mut g);
        g.replay_on = false;
        g.preview = None;
        self.stop_encoder_locked(&mut g);
        if let Some(mut c) = g.idle_preview.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Studio {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Arguments joined for the log, quoting any with spaces (copy-paste friendly).
pub fn quote_args(args: &[String]) -> String {
    args.iter().map(|a| if a.contains(' ') || a.contains(';') || a.is_empty() { format!("\"{a}\"") } else { a.clone() }).collect::<Vec<_>>().join(" ")
}

/// Silence at 48 kHz stereo, by the wall clock, for when there is no mixer (CLI and tests).
fn silence_source() -> Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(200);
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut sent: u64 = 0;
        loop {
            std::thread::sleep(Duration::from_millis(10));
            let due = (start.elapsed().as_secs_f64() * crate::audio::RATE as f64) as u64;
            let n = due.saturating_sub(sent).min(9600);
            sent = due;
            if n == 0 {
                continue;
            }
            if tx.send(vec![0u8; n as usize * 8]).is_err() {
                break;
            }
        }
    });
    rx
}

/// Writes tags to a temporary FLV and remuxes it into dir as "TekStream Replay <time>.<ext>".
pub fn save_clip(ff: &Path, dir: &Path, container: &str, header: &[u8], startup: &[Tag], tags: &[Tag]) -> crate::Result<PathBuf> {
    util::check_writable(dir)?;
    let ext = if container == "mkv" { "mkv" } else { "mp4" };
    let target = util::unique_path(dir, &util::timestamp_stem("TekStream Replay"), ext);
    let flv = std::env::temp_dir().join(format!("tekstream-replay-{}-{}.flv", std::process::id(), Instant::now().elapsed().as_nanos()));
    let bytes = crate::flv::write_file(header, startup, tags);
    std::fs::write(&flv, &bytes).map_err(|e| format!("Could not write the replay: {e}"))?;
    let r = pipeline::remux_to(ff, &flv, &target);
    let _ = std::fs::remove_file(&flv);
    r
}

fn stream_supervisor(ff: PathBuf, args: Vec<String>, shared: Arc<Shared>, stop: Arc<AtomicBool>) {
    let mut attempt: u32 = 0;
    let mut args = args;
    // Ask the relay for progress lines so we know when packets are really flowing.
    let insert_at = args.iter().position(|a| a == "-f").unwrap_or(0);
    args.splice(insert_at..insert_at, ["-progress".to_string(), "pipe:2".to_string()]);
    while !stop.load(Ordering::Relaxed) {
        *lock(&shared.stream_state) = StreamState::Connecting { attempt };
        let spawned = ManagedChild::spawn(crate::ffmpeg::command(&ff).args(&args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()));
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                shared.log("error", &format!("Could not start the stream relay: {e}"));
                *lock(&shared.stream_state) = StreamState::Off;
                return;
            }
        };
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(256);
        let writer = child.stdin.take().and_then(|s| spawn_writer(s, rx, "tekstream-relay"));
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let live = Arc::new(AtomicBool::new(false));
        let errt = child.stderr.take().and_then(|e| spawn_stderr(e, tail.clone(), None, Some(live.clone())));
        let slot = shared.add_slot(tx, false);
        let started = Instant::now();
        let mut announced = false;
        let status = loop {
            if stop.load(Ordering::Relaxed) {
                break None;
            }
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) => {}
                Err(_) => break None,
            }
            if live.load(Ordering::Relaxed) && !announced {
                announced = true;
                *lock(&shared.stream_state) = StreamState::Live { since_s: shared.born.elapsed().as_secs_f64() };
                shared.log("info", if attempt == 0 { "Live" } else { "Reconnected; live again" });
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        shared.remove_slot(slot);
        if let Some(w) = writer {
            let _ = w.join();
        }
        let _ = kill_after(&mut child, Duration::from_secs(5));
        if let Some(t) = errt {
            let _ = t.join();
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let why = lock(&tail).iter().rev().find(|l| !l.is_empty()).cloned().unwrap_or_else(|| "connection closed".into());
        shared.log("warn", &format!("Stream dropped ({}): {why}", status.map(|s| s.to_string()).unwrap_or_default()));
        if started.elapsed() > STABLE_AFTER {
            attempt = 0;
        }
        let wait = backoff(attempt);
        attempt += 1;
        shared.stream_reconnects.fetch_add(1, Ordering::Relaxed);
        let until = Instant::now() + wait;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            *lock(&shared.stream_state) = StreamState::Reconnecting { attempt, retry_in_s: until.saturating_duration_since(Instant::now()).as_secs_f64() };
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    *lock(&shared.stream_state) = StreamState::Off;
}
