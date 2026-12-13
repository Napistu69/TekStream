//! TekStream's own audio mixer.
//!
//! FFmpeg cannot capture Windows desktop sound (it has no WASAPI loopback input), and changing a
//! volume inside an FFmpeg filter graph means restarting it, which would drop a livestream. So
//! TekStream captures the microphone and the desktop sound itself (cpal: WASAPI shared mode on
//! Windows, where opening an *output* device for input is WASAPI loopback; ALSA on Linux), mixes
//! them here at 48 kHz stereo with live gain, mute, meters and optional RNNoise noise suppression
//! (nnnoiseless, BSD-3-Clause), and pipes the mix into the encoder as raw 32-bit float PCM.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use serde::{Deserialize, Serialize};

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// FFmpeg input arguments matching the PCM TekStream writes to the encoder's stdin.
/// probesize/analyzeduration are tiny so FFmpeg starts at once instead of buffering 5 s of live sound.
pub const PCM_INPUT_ARGS: [&str; 14] = ["-thread_queue_size", "1024", "-probesize", "32", "-analyzeduration", "0", "-f", "f32le", "-ar", "48000", "-ac", "2", "-i", "pipe:0"];
/// Most latency a capture ring may build up before old samples are dropped (clock drift guard).
const MAX_RING_SECS: f32 = 0.25;

// ---------- devices ----------

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    pub name: String,
    pub is_default: bool,
    pub channels: u16,
    pub sample_rate: u32,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevices {
    pub host: String,
    /// Microphones and line inputs.
    pub inputs: Vec<AudioDevice>,
    /// Speakers and headphones. On Windows TekStream records what plays on these (loopback).
    pub outputs: Vec<AudioDevice>,
    pub loopback_supported: bool,
}

fn device_name(d: &cpal::Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "Unknown device".into())
}

/// Every audio device, without opening any of them.
pub fn list_devices() -> AudioDevices {
    let host = cpal::default_host();
    let mut list = AudioDevices { host: format!("{:?}", host.id()), loopback_supported: cfg!(windows), ..Default::default() };
    let def_in = host.default_input_device().map(|d| device_name(&d));
    let def_out = host.default_output_device().map(|d| device_name(&d));
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            if let Ok(c) = d.default_input_config() {
                let name = device_name(&d);
                list.inputs.push(AudioDevice { is_default: Some(&name) == def_in.as_ref(), name, channels: c.channels(), sample_rate: c.sample_rate() });
            }
        }
    }
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            if let Ok(c) = d.default_output_config() {
                let name = device_name(&d);
                list.outputs.push(AudioDevice { is_default: Some(&name) == def_out.as_ref(), name, channels: c.channels(), sample_rate: c.sample_rate() });
            }
        }
    }
    list
}

// ---------- pure DSP pieces (tested without sound cards) ----------

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn gain_to_db(g: f32) -> f32 {
    if g <= 1e-9 { -120.0 } else { 20.0 * g.log10() }
}

/// Converts any channel count to stereo (mono is copied to both sides, extra channels dropped).
pub fn to_stereo(input: &[f32], channels: usize, out: &mut Vec<f32>) {
    let ch = channels.max(1);
    for frame in input.chunks(ch) {
        let (l, r) = match ch {
            1 => (frame[0], frame[0]),
            _ => (frame[0], *frame.get(1).unwrap_or(&frame[0])),
        };
        out.push(l);
        out.push(r);
    }
}

/// Linear-interpolation stereo resampler that keeps its phase across calls.
pub struct Resampler {
    ratio: f64,
    pos: f64,
    last: [f32; 2],
    primed: bool,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        Resampler { ratio: from as f64 / to as f64, pos: 0.0, last: [0.0; 2], primed: false }
    }

    pub fn is_passthrough(&self) -> bool {
        (self.ratio - 1.0).abs() < 1e-9
    }

    /// Stereo interleaved in, stereo interleaved out at the target rate.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.is_passthrough() {
            out.extend_from_slice(input);
            return;
        }
        let frames = input.len() / 2;
        if frames == 0 {
            return;
        }
        if !self.primed {
            self.last = [input[0], input[1]];
            self.primed = true;
        }
        // Sample at fractional positions pos in [-1, frames - 1], where -1 is the previous call's last frame.
        let at = |i: isize, c: usize, last: &[f32; 2]| if i < 0 { last[c] } else { input[i as usize * 2 + c] };
        while self.pos < (frames - 1) as f64 {
            let i = self.pos.floor() as isize;
            let t = (self.pos - i as f64) as f32;
            for c in 0..2 {
                let a = at(i, c, &self.last);
                let b = at(i + 1, c, &self.last);
                out.push(a + (b - a) * t);
            }
            self.pos += self.ratio;
        }
        self.pos -= frames as f64;
        self.last = [input[(frames - 1) * 2], input[(frames - 1) * 2 + 1]];
    }
}

/// RNNoise-style noise suppression on a stereo stream (processed as mono, then copied back to
/// both sides; a microphone is mono anyway). Adds one 10 ms frame of delay.
pub struct Denoiser {
    state: Box<nnnoiseless::DenoiseState<'static>>,
    inbuf: Vec<f32>,
    outbuf: VecDeque<f32>,
    frame_out: Vec<f32>,
}

impl Default for Denoiser {
    fn default() -> Self {
        Self::new()
    }
}

impl Denoiser {
    pub const FRAME: usize = nnnoiseless::DenoiseState::FRAME_SIZE;

    pub fn new() -> Denoiser {
        let mut outbuf = VecDeque::new();
        outbuf.extend(std::iter::repeat_n(0.0, Self::FRAME * 2));
        Denoiser { state: nnnoiseless::DenoiseState::new(), inbuf: Vec::with_capacity(Self::FRAME), outbuf, frame_out: vec![0.0; Self::FRAME] }
    }

    /// In-place: stereo interleaved samples in -1..1.
    pub fn process(&mut self, stereo: &mut [f32]) {
        for fr in stereo.chunks(2) {
            let m = (fr[0] + *fr.get(1).unwrap_or(&fr[0])) * 0.5;
            self.inbuf.push(m * 32768.0);
            if self.inbuf.len() == Self::FRAME {
                self.state.process_frame(&mut self.frame_out, &self.inbuf);
                for v in &self.frame_out {
                    let s = (v / 32768.0).clamp(-1.0, 1.0);
                    self.outbuf.push_back(s);
                    self.outbuf.push_back(s);
                }
                self.inbuf.clear();
            }
        }
        for s in stereo.iter_mut() {
            *s = self.outbuf.pop_front().unwrap_or(0.0);
        }
    }
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Level {
    /// dBFS, -120 for silence.
    pub peak_db: f32,
    pub rms_db: f32,
}

pub fn measure(stereo: &[f32]) -> Level {
    if stereo.is_empty() {
        return Level { peak_db: -120.0, rms_db: -120.0 };
    }
    let mut peak = 0f32;
    let mut sum = 0f64;
    for s in stereo {
        peak = peak.max(s.abs());
        sum += (*s as f64) * (*s as f64);
    }
    let rms = (sum / stereo.len() as f64).sqrt() as f32;
    Level { peak_db: gain_to_db(peak), rms_db: gain_to_db(rms) }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum ChannelId {
    Mic,
    Desktop,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ChannelSettings {
    pub gain_db: f32,
    pub muted: bool,
    pub noise_suppression: bool,
}

impl Default for ChannelSettings {
    fn default() -> Self {
        ChannelSettings { gain_db: 0.0, muted: false, noise_suppression: false }
    }
}

impl ChannelSettings {
    pub fn normalized(mut self) -> Self {
        if !self.gain_db.is_finite() {
            self.gain_db = 0.0;
        }
        self.gain_db = self.gain_db.clamp(-60.0, 20.0);
        self
    }
}

/// One mixer input: a ring of stereo samples at 48 kHz fed by a capture thread.
pub struct Channel {
    pub settings: ChannelSettings,
    pub ring: VecDeque<f32>,
    pub level: Level,
    pub active: bool,
    denoise: Option<Denoiser>,
}

impl Channel {
    fn new() -> Channel {
        Channel { settings: ChannelSettings::default(), ring: VecDeque::new(), level: Level { peak_db: -120.0, rms_db: -120.0 }, active: false, denoise: None }
    }

    /// Adds captured stereo samples, dropping the oldest if more than MAX_RING_SECS piled up.
    pub fn push(&mut self, stereo: &[f32]) {
        self.ring.extend(stereo.iter().copied());
        let max = (RATE as f32 * MAX_RING_SECS) as usize * CHANNELS;
        if self.ring.len() > max {
            let extra = self.ring.len() - max;
            let extra = extra - extra % CHANNELS;
            self.ring.drain(..extra);
        }
    }
}

/// The mixer without any sound card: two channels in, one stereo mix out. Fully testable.
pub struct MixerCore {
    pub mic: Channel,
    pub desktop: Channel,
    pub master: Level,
    pub underruns: u64,
}

impl Default for MixerCore {
    fn default() -> Self {
        MixerCore { mic: Channel::new(), desktop: Channel::new(), master: Level { peak_db: -120.0, rms_db: -120.0 }, underruns: 0 }
    }
}

impl MixerCore {
    pub fn channel(&mut self, id: ChannelId) -> &mut Channel {
        match id {
            ChannelId::Mic => &mut self.mic,
            ChannelId::Desktop => &mut self.desktop,
        }
    }

    pub fn set(&mut self, id: ChannelId, s: ChannelSettings) {
        let ch = self.channel(id);
        ch.settings = s.normalized();
        if ch.settings.noise_suppression && ch.denoise.is_none() {
            ch.denoise = Some(Denoiser::new());
        }
        if !ch.settings.noise_suppression {
            ch.denoise = None;
        }
    }

    /// Mixes frames frames of stereo. Missing input (device stalled or absent) is silence.
    pub fn mix(&mut self, frames: usize) -> Vec<f32> {
        let n = frames * CHANNELS;
        let mut out = vec![0f32; n];
        let mut scratch = vec![0f32; n];
        for ch in [&mut self.mic, &mut self.desktop] {
            let avail = ch.ring.len().min(n);
            if ch.active && avail < n {
                self.underruns += 1;
            }
            scratch.iter_mut().for_each(|s| *s = 0.0);
            for (i, s) in ch.ring.drain(..avail).enumerate() {
                scratch[i] = s;
            }
            if let Some(d) = ch.denoise.as_mut() {
                d.process(&mut scratch);
            }
            let g = if ch.settings.muted { 0.0 } else { db_to_gain(ch.settings.gain_db) };
            for s in scratch.iter_mut() {
                *s *= g;
            }
            // The meter shows what goes into the mix (after gain and mute), like a fader meter.
            ch.level = measure(&scratch);
            for (o, s) in out.iter_mut().zip(&scratch) {
                *o += *s;
            }
        }
        for o in out.iter_mut() {
            *o = o.clamp(-1.0, 1.0);
        }
        self.master = measure(&out);
        out
    }
}

pub fn f32_to_le_bytes(samples: &[f32]) -> Vec<u8> {
    let mut b = Vec::with_capacity(samples.len() * 4);
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}

/// A sine tone for tests and the self-check.
pub fn tone(freq: f32, amp: f32, frames: usize, rate: u32) -> Vec<f32> {
    let mut v = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let s = amp * (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin();
        v.push(s);
        v.push(s);
    }
    v
}

// ---------- the live engine ----------

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MeterSnapshot {
    pub mic: Level,
    pub desktop: Level,
    pub master: Level,
    pub mic_settings: ChannelSettings,
    pub desktop_settings: ChannelSettings,
    pub mic_device: Option<String>,
    pub desktop_device: Option<String>,
    pub problems: Vec<String>,
    pub underruns: u64,
}

struct StreamHolder {
    close: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for StreamHolder {
    fn drop(&mut self) {
        self.close.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn find_device(input: bool, name: &str) -> Option<cpal::Device> {
    let host = cpal::default_host();
    let devs: Vec<cpal::Device> = if input { host.input_devices().ok().map(|d| d.collect()) } else { host.output_devices().ok().map(|d| d.collect()) }.unwrap_or_default();
    let n = name.trim();
    if n.is_empty() || n.eq_ignore_ascii_case("default") {
        return if input { host.default_input_device() } else { host.default_output_device() };
    }
    devs.into_iter().find(|d| device_name(d) == n)
}

fn build_capture<T>(dev: &cpal::Device, cfg: cpal::StreamConfig, shared: Arc<Mutex<MixerCore>>, id: ChannelId) -> Result<cpal::Stream, String>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let ch = cfg.channels as usize;
    let mut rs = Resampler::new(cfg.sample_rate, RATE);
    let mut conv: Vec<f32> = Vec::new();
    let mut stereo: Vec<f32> = Vec::new();
    let mut out: Vec<f32> = Vec::new();
    dev.build_input_stream::<T, _, _>(
        cfg,
        move |data: &[T], _| {
            conv.clear();
            conv.extend(data.iter().map(|s| f32::from_sample_(*s)));
            stereo.clear();
            to_stereo(&conv, ch, &mut stereo);
            out.clear();
            rs.process(&stereo, &mut out);
            if let Ok(mut m) = shared.lock() {
                m.channel(id).push(&out);
            }
        },
        |e| eprintln!("TekStream audio capture error: {e}"),
        None,
    )
    .map_err(|e| format!("The sound device would not open: {e}"))
}

/// Opens device for capture on its own thread (cpal streams are not Send everywhere).
fn open_capture(input: bool, name: String, shared: Arc<Mutex<MixerCore>>, id: ChannelId) -> Result<(StreamHolder, String), String> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<String, String>>();
    let (close_tx, close_rx) = mpsc::channel::<()>();
    let thread = std::thread::Builder::new()
        .name("tekstream-audio-capture".into())
        .spawn(move || {
            let built = (|| {
                let dev = find_device(input, &name).ok_or_else(|| format!("Sound device \"{name}\" not found."))?;
                let dname = device_name(&dev);
                let sc = if input { dev.default_input_config() } else { dev.default_output_config() }.map_err(|e| format!("{dname}: {e}"))?;
                let cfg = sc.config();
                let s = match sc.sample_format() {
                    SampleFormat::F32 => build_capture::<f32>(&dev, cfg, shared, id),
                    SampleFormat::I16 => build_capture::<i16>(&dev, cfg, shared, id),
                    SampleFormat::U16 => build_capture::<u16>(&dev, cfg, shared, id),
                    SampleFormat::I32 => build_capture::<i32>(&dev, cfg, shared, id),
                    other => Err(format!("{dname}: sample format {other:?} is not supported")),
                }?;
                s.play().map_err(|e| format!("{dname} would not start: {e}"))?;
                Ok::<_, String>((s, dname))
            })();
            match built {
                Ok((stream, dname)) => {
                    let _ = ready_tx.send(Ok(dname));
                    let _ = close_rx.recv();
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        })
        .map_err(|e| e.to_string())?;
    match ready_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(dname)) => Ok((StreamHolder { close: Some(close_tx), thread: Some(thread) }, dname)),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => Err("The sound device did not answer in time.".into()),
    }
}

/// The running mixer: capture threads, a 10 ms mixing clock, meters, and an optional PCM tap
/// that feeds the encoder.
pub struct AudioEngine {
    core: Arc<Mutex<MixerCore>>,
    tap: Arc<Mutex<Option<SyncSender<Vec<u8>>>>>,
    stop: Arc<AtomicBool>,
    clock: Option<JoinHandle<()>>,
    mic: Option<StreamHolder>,
    desktop: Option<StreamHolder>,
    mic_name: Option<String>,
    desktop_name: Option<String>,
    problems: Vec<String>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    /// Starts the mixing clock with no devices (silence until devices are opened).
    pub fn new() -> AudioEngine {
        let core = Arc::new(Mutex::new(MixerCore::default()));
        let tap: Arc<Mutex<Option<SyncSender<Vec<u8>>>>> = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (c, t, s) = (core.clone(), tap.clone(), stop.clone());
        let clock = std::thread::Builder::new()
            .name("tekstream-mixer".into())
            .spawn(move || {
                let start = Instant::now();
                let mut produced: u64 = 0;
                while !s.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                    let due = (start.elapsed().as_secs_f64() * RATE as f64) as u64;
                    let n = due.saturating_sub(produced).min(RATE as u64 / 5) as usize;
                    if n == 0 {
                        continue;
                    }
                    produced = due;
                    let mix = match c.lock() {
                        Ok(mut m) => m.mix(n),
                        Err(_) => break,
                    };
                    let mut tap = t.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(tx) = tap.as_ref() {
                        match tx.try_send(f32_to_le_bytes(&mix)) {
                            Ok(()) | Err(TrySendError::Full(_)) => {}
                            Err(TrySendError::Disconnected(_)) => *tap = None,
                        }
                    }
                }
            })
            .ok();
        AudioEngine { core, tap, stop, clock, mic: None, desktop: None, mic_name: None, desktop_name: None, problems: Vec::new() }
    }

    /// Opens (or closes, with None) the microphone and desktop-sound devices.
    /// "default" means the system default device.
    pub fn set_devices(&mut self, mic: Option<&str>, desktop: Option<&str>) {
        self.problems.clear();
        self.mic = None;
        self.desktop = None;
        self.mic_name = None;
        self.desktop_name = None;
        if let Ok(mut m) = self.core.lock() {
            m.mic.active = false;
            m.desktop.active = false;
            m.mic.ring.clear();
            m.desktop.ring.clear();
        }
        if let Some(name) = mic {
            match open_capture(true, name.to_string(), self.core.clone(), ChannelId::Mic) {
                Ok((h, n)) => {
                    self.mic = Some(h);
                    self.mic_name = Some(n);
                    if let Ok(mut m) = self.core.lock() {
                        m.mic.active = true;
                    }
                }
                Err(e) => self.problems.push(format!("Microphone: {e}")),
            }
        }
        if let Some(name) = desktop {
            if !cfg!(windows) {
                self.problems.push("Desktop sound capture (WASAPI loopback) is a Windows feature in TekStream v0.1.".into());
            } else {
                match open_capture(false, name.to_string(), self.core.clone(), ChannelId::Desktop) {
                    Ok((h, n)) => {
                        self.desktop = Some(h);
                        self.desktop_name = Some(n);
                        if let Ok(mut m) = self.core.lock() {
                            m.desktop.active = true;
                        }
                    }
                    Err(e) => self.problems.push(format!("Desktop sound: {e}")),
                }
            }
        }
    }

    pub fn set_channel(&self, id: ChannelId, s: ChannelSettings) {
        if let Ok(mut m) = self.core.lock() {
            m.set(id, s);
        }
    }

    pub fn channel_settings(&self, id: ChannelId) -> ChannelSettings {
        self.core.lock().map(|mut m| m.channel(id).settings).unwrap_or_default()
    }

    pub fn meters(&self) -> MeterSnapshot {
        let m = self.core.lock().unwrap_or_else(|p| p.into_inner());
        MeterSnapshot {
            mic: m.mic.level,
            desktop: m.desktop.level,
            master: m.master,
            mic_settings: m.mic.settings,
            desktop_settings: m.desktop.settings,
            mic_device: self.mic_name.clone(),
            desktop_device: self.desktop_name.clone(),
            problems: self.problems.clone(),
            underruns: m.underruns,
        }
    }

    /// A stream of mixed PCM (f32le, 48 kHz, stereo) in roughly 10 ms chunks. Replaces any
    /// earlier tap. Up to 2 s is buffered; if the reader stalls longer, chunks are dropped.
    pub fn tap(&self) -> Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::sync_channel(200);
        *self.tap.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        rx
    }

    pub fn untap(&self) {
        *self.tap.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Pushes samples straight into a channel (tests and the self-check use this).
    pub fn inject(&self, id: ChannelId, stereo: &[f32]) {
        if let Ok(mut m) = self.core.lock() {
            m.channel(id).push(stereo);
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.mic = None;
        self.desktop = None;
        if let Some(t) = self.clock.take() {
            let _ = t.join();
        }
    }
}
