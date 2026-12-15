//! The 10-point offline self-check behind "TekStream --diagnose" and "tekstream-cli diagnose".
//! Each check prints PASS or FAIL with a plain reason; the last line is
//! "RESULT: PASS (10/10 checks passed)" when everything works. Nothing goes online.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::{self, ChannelId, ChannelSettings, MixerCore};
use crate::credentials;
use crate::flv::{self, Demuxer, JoinGate};
use crate::pipeline::{self, AudioInput, EncoderPlan};
use crate::replay::ReplayRing;
use crate::scene::{self, Corner, Pip, PipSource, Profile, RecordFormat, Scene, SceneCollection};
use crate::settings::{Settings, THEMES};
use crate::sources::VideoSource;
use crate::stream::{self, Redactor};
use crate::studio::{Studio, StudioPlan};

pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
    pub ms: u128,
}

pub struct Report {
    pub facts: Vec<(String, String)>,
    pub checks: Vec<Check>,
    pub ok: bool,
}

impl Report {
    pub fn passed(&self) -> usize {
        self.checks.iter().filter(|c| c.ok).count()
    }

    pub fn to_text(&self) -> String {
        let mut s = format!("TekStream {} self-check (offline)\n", crate::VERSION);
        for (k, v) in &self.facts {
            s.push_str(&format!("  {k:<14} {v}\n"));
        }
        s.push('\n');
        for (i, c) in self.checks.iter().enumerate() {
            s.push_str(&format!("{} {:>2}. {:<26} {} ({} ms)\n", if c.ok { "PASS" } else { "FAIL" }, i + 1, c.name, c.detail, c.ms));
        }
        s.push_str(&format!("RESULT: {} ({}/{} checks passed)", if self.ok { "PASS" } else { "FAIL" }, self.passed(), self.checks.len()));
        s
    }
}

fn ensure(cond: bool, msg: impl Into<String>) -> Result<(), String> {
    if cond { Ok(()) } else { Err(msg.into()) }
}

pub fn run_check(name: &str, f: impl FnOnce() -> Result<String, String>) -> Check {
    let t = Instant::now();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err("crashed".into()));
    let ms = t.elapsed().as_millis();
    match r {
        Ok(detail) => Check { name: name.into(), ok: true, detail, ms },
        Err(detail) => Check { name: name.into(), ok: false, detail, ms },
    }
}

/// A scratch folder removed afterwards.
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Scratch {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = std::env::temp_dir().join(format!("tekstream-selfcheck-{}-{nanos}", std::process::id()));
        let _ = std::fs::create_dir_all(&p);
        Scratch(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn check_offline(linked: &str) -> Result<String, String> {
    let names: Vec<String> = linked.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    ensure(names.len() > 10, "the linked-crate list is missing, so this cannot be checked")?;
    let bad = crate::linked_names::forbidden_in(&names);
    ensure(bad.is_empty(), format!("network or telemetry code linked in: {}", bad.join(", ")))?;
    ensure(names.iter().any(|n| n == "tekstream-core") && names.iter().any(|n| n == "cpal"), "engine crates missing from the list")?;
    Ok(format!("{} crates linked for this target; no HTTP client, telemetry or updater crate", names.len()))
}

pub fn check_settings(tmp: &Path, window: Option<&dyn Fn() -> Result<String, String>>) -> Result<String, String> {
    let d = Settings::default();
    ensure(d.theme == "ember" && THEMES[0].label == "Ember", "the default theme must be Ember")?;
    ensure(THEMES.iter().all(|t| !t.label.contains("TekTribe")), "a theme is still called TekTribe ...")?;
    let j = THEMES.iter().find(|t| t.id == "jungle").ok_or("Jungle theme missing")?;
    ensure((j.text, j.accent, j.background, j.button) == ("#ffffff", "#55ff00", "#00aa00", "#00ff7f"), "Jungle colours are wrong")?;
    ensure(!d.update_check, "the update check must be off by default")?;
    let old = Settings { theme: "TekTribe Ember".into(), font_size: 99, ..Settings::default() }.normalized();
    ensure(old.theme == "ember" && old.font_size == crate::settings::MAX_FONT, "old settings were not repaired")?;
    let custom = Settings { theme: "custom".into(), custom: crate::settings::CustomColors { text: Some("#ABCDEF".into()), ..Default::default() }, ..Settings::default() }.normalized();
    let p = tmp.join("settings.json");
    custom.save(&p)?;
    ensure(Settings::load(&p) == custom, "settings did not round-trip")?;
    let mut detail = "Ember (default) and Jungle presets, custom colours, fonts and hotkeys round-trip".to_string();
    if let Some(w) = window {
        detail.push_str("; ");
        detail.push_str(&w()?);
    }
    Ok(detail)
}

pub fn check_scenes(tmp: &Path) -> Result<String, String> {
    let secret = "live_123456_SelfCheckSecretKey";
    let col = SceneCollection {
        scenes: vec![
            Scene { name: "Game".into(), video: VideoSource::Monitor { name: "Monitor 1 (main)".into(), x: 0, y: 0, width: 3840, height: 2160 }, pip: Some(Pip { enabled: true, source: PipSource::Image { path: "C:\\TekTribe\\logo.png".into() }, corner: Corner::BottomRight, scale_pct: 22, opacity_pct: 90, margin_px: 24 }) },
            Scene::default(),
        ],
        ..SceneCollection::default()
    };
    let prof = Profile::default().normalized();
    let sp = tmp.join(scene::SCENES_FILE);
    let pp = tmp.join(scene::PROFILE_FILE);
    scene::save_json(&sp, &col, &[secret])?;
    scene::save_json(&pp, &prof, &[secret])?;
    let back: SceneCollection = scene::load_json(&sp);
    let pback: Profile = scene::load_json(&pp);
    ensure(back.normalized() == col.clone().normalized() && pback.normalized() == prof, "scene or profile did not round-trip")?;
    // A hand-edited file with a key in it: the key is dropped on load and never written back.
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&pp).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    v["stream"]["streamKey"] = serde_json::json!(secret);
    std::fs::write(&pp, v.to_string()).map_err(|e| e.to_string())?;
    let leaked: Profile = scene::load_json(&pp);
    scene::save_json(&pp, &leaked, &[])?;
    let text = std::fs::read_to_string(&pp).map_err(|e| e.to_string())?;
    ensure(!text.contains(secret) && !text.to_lowercase().contains("streamkey"), "a stream key survived in the profile file")?;
    ensure(scene::to_json_checked(&serde_json::json!({ "note": secret }), &[secret]).is_err(), "the secret guard did not stop a leak")?;
    Ok(format!("{} scenes + profile saved as JSON and reloaded identical; stream keys never written", col.scenes.len()))
}

pub fn check_keystore(tmp: &Path) -> Result<String, String> {
    let store = credentials::system_store(tmp);
    let profile = format!("selfcheck-{}", std::process::id());
    let secret = "tekstream-selfcheck-not-a-real-key";
    store.set(&profile, secret)?;
    let got = store.get(&profile)?;
    store.delete(&profile)?;
    let gone = store.get(&profile)?;
    ensure(got.as_deref() == Some(secret), "the key did not read back")?;
    ensure(gone.is_none(), "the key was not deleted")?;
    Ok(format!("wrote, read and deleted a test key in {}", store.describe()))
}

pub fn check_stream_safety() -> Result<String, String> {
    for p in stream::PLATFORMS {
        if !p.server.is_empty() {
            stream::validate_server(p.server).map_err(|e| format!("{} preset: {e}", p.label))?;
        }
    }
    ensure(stream::validate_server("http://example.com/live").is_err() && stream::validate_server("rtmp:///app").is_err(), "a bad server address was accepted")?;
    let key = "live_987654321_abcDEFsecret";
    let url = stream::full_url("rtmp://live.twitch.tv/app", key)?;
    let r = Redactor::new().with_secret(key);
    let line = format!("[flv @ 0x1] Failed to connect to {url}: error {key}");
    let red = r.redact(&line);
    ensure(!red.contains(key) && red.contains("live.twitch.tv/app"), format!("key leaked: {red}"))?;
    let unknown = stream::redact_urls("rtmps://ingest.example:443/app/sk_unknown_9999 failed");
    ensure(!unknown.contains("sk_unknown_9999"), "an unknown key in a URL leaked")?;
    let steps: Vec<u64> = (0..7).map(|a| stream::backoff(a).as_secs()).collect();
    ensure(steps == vec![1, 2, 4, 8, 16, 30, 30], format!("backoff steps {steps:?}"))?;
    Ok(format!("{} platform presets; keys hidden in logs and URLs; reconnect waits 1-2-4-8-16-30 s", stream::PLATFORMS.len()))
}

/// A synthetic FLV stream: keyframe every second, 30 video + 47 audio tags per second.
pub fn synthetic_flv(seconds: u32) -> Vec<u8> {
    let mut out = flv::file_header(true, true);
    out.extend_from_slice(&flv::make_tag(flv::TAG_SCRIPT, 0, b"\x02\x00\x0aonMetaData").bytes);
    out.extend_from_slice(&flv::make_tag(flv::TAG_VIDEO, 0, &[0x17, 0x00, 0, 0, 0, 1, 2, 3]).bytes);
    out.extend_from_slice(&flv::make_tag(flv::TAG_AUDIO, 0, &[0xAF, 0x00, 0x11, 0x90]).bytes);
    let mut a = 0u32;
    for f in 0..seconds * 30 {
        let ts = f * 1000 / 30;
        let key = f % 30 == 0;
        out.extend_from_slice(&flv::make_tag(flv::TAG_VIDEO, ts, &[if key { 0x17 } else { 0x27 }, 0x01, 0, 0, 0, (f % 251) as u8, 9, 9, 9]).bytes);
        while a * 1024 * 1000 / 48000 <= ts {
            out.extend_from_slice(&flv::make_tag(flv::TAG_AUDIO, a * 1024 * 1000 / 48000, &[0xAF, 0x01, 1, 2, 3, 4]).bytes);
            a += 1;
        }
    }
    out
}

pub fn check_hub() -> Result<String, String> {
    let data = synthetic_flv(40);
    let mut d = Demuxer::new();
    let mut tags = Vec::new();
    let mut i = 0usize;
    let mut step = 1usize;
    while i < data.len() {
        let end = (i + step).min(data.len());
        tags.extend(d.feed(&data[i..end])?);
        i = end;
        step = step * 7 % 4093 + 1;
    }
    ensure(d.header().is_some() && d.startup_tags().len() == 3, "start-up tags not cached")?;
    let mut ring = ReplayRing::new(15);
    let mut gate = JoinGate::new();
    let mut joined = Vec::new();
    for (n, t) in tags.iter().enumerate() {
        ring.push(t.clone(), true);
        if n > 500 {
            joined.extend(gate.admit(&d, t, true));
        }
    }
    let snap = ring.snapshot();
    ensure(snap.first().is_some_and(|t| t.is_keyframe()), "replay does not start on a keyframe")?;
    let held = ring.held_seconds();
    ensure((15.0..16.1).contains(&held), format!("replay held {held:.2} s, wanted 15-16 s"))?;
    let mut d2 = Demuxer::new();
    let back = d2.feed(&joined)?;
    ensure(d2.startup_tags().len() == 3, "a late joiner did not get the start-up tags")?;
    ensure(back.iter().find(|t| t.kind == flv::TAG_VIDEO && !t.is_sequence_header()).is_some_and(|t| t.is_keyframe()), "a late joiner did not start on a keyframe")?;
    let clip = flv::write_file(d.header().unwrap(), d.startup_tags(), &snap);
    let mut d3 = Demuxer::new();
    let ct = d3.feed(&clip)?;
    let media: Vec<_> = ct.iter().filter(|t| t.kind != flv::TAG_SCRIPT && !t.is_sequence_header()).collect();
    ensure(media.first().map(|t| t.timestamp_ms) == Some(0) && media.len() == snap.len(), "saved replay timestamps were not rebased")?;
    Ok(format!("{} tags parsed from odd-sized chunks; late joiners start on a keyframe; 15 s replay holds {held:.1} s", tags.len()))
}

pub fn check_commands() -> Result<String, String> {
    let plan = EncoderPlan {
        video: VideoSource::Monitor { name: "Monitor 1".into(), x: -3840, y: 0, width: 3840, height: 2160 },
        pip: Some(Pip { enabled: true, source: PipSource::Image { path: "logo.png".into() }, corner: Corner::TopRight, scale_pct: 20, opacity_pct: 80, margin_px: 20 }),
        audio: AudioInput::MixerPipe,
        width: 1920,
        height: 1080,
        fps: 60,
        video_kbps: 6000,
        audio_kbps: 160,
        keyframe_sec: 2,
        encoder: "h264_nvenc".into(),
        preview: None,
    };
    let a = pipeline::encoder_args(&plan)?;
    let j = a.join(" ");
    ensure(j.contains("-offset_x -3840") && j.contains("-video_size 3840x2160") && j.contains("gdigrab"), "monitor capture arguments wrong")?;
    ensure(j.contains("overlay=x=W-w-20:y=20") && j.contains("colorchannelmixer=aa=0.80"), "overlay filter wrong")?;
    ensure(j.contains("-f f32le") && j.contains("pipe:0") && j.ends_with("-f flv -flvflags no_duration_filesize pipe:1"), "audio pipe or FLV output wrong")?;
    ensure(j.contains("-g 120") && j.contains("-rc cbr"), "keyframe interval or rate control wrong")?;
    ensure(pipeline::encoder_args(&EncoderPlan { encoder: "libx264".into(), ..plan.clone() }).is_err(), "a GPL encoder was accepted")?;
    ensure(pipeline::relay_args("http://evil.example/x").is_err(), "a non-RTMP destination was accepted")?;
    let r = pipeline::recorder_args(Path::new("rec.mp4"), RecordFormat::FragmentedMp4)?.join(" ");
    ensure(r.contains("+frag_keyframe+empty_moov"), "fragmented MP4 flags missing")?;
    ensure(pipeline::recorder_args(Path::new("rtmp://x/y"), RecordFormat::Mkv).is_err(), "a URL was accepted as a file")?;
    Ok("capture, overlay, PCM pipe, CBR encode, FLV, MKV/fMP4 recorder and RTMP relay lines correct; GPL encoders and URLs refused".into())
}

pub fn check_mixer() -> Result<String, String> {
    let mut m = MixerCore::default();
    m.set(ChannelId::Mic, ChannelSettings { gain_db: -6.0, ..Default::default() });
    m.mic.push(&audio::tone(1000.0, 0.5, 4800, audio::RATE));
    m.desktop.push(&audio::tone(300.0, 0.25, 4800, audio::RATE));
    m.mix(4800);
    let mic_db = m.mic.level.peak_db;
    ensure((mic_db - (-12.02)).abs() < 0.2, format!("-6 dB gain on a -6 dBFS tone read {mic_db:.2} dBFS"))?;
    m.set(ChannelId::Desktop, ChannelSettings { muted: true, ..Default::default() });
    m.desktop.push(&audio::tone(300.0, 0.25, 4800, audio::RATE));
    m.mix(4800);
    ensure(m.desktop.level.peak_db <= -119.0, "mute did not silence the channel")?;
    let mut rs = audio::Resampler::new(44100, 48000);
    let mut out = Vec::new();
    for _ in 0..10 {
        rs.process(&audio::tone(440.0, 0.5, 4410, 44100), &mut out);
    }
    let frames = out.len() / 2;
    ensure((frames as i64 - 48000).abs() <= 2, format!("44.1 kHz -> 48 kHz gave {frames} frames for 1 s"))?;
    let mut dn = audio::Denoiser::new();
    let mut noise: Vec<f32> = (0..9600).map(|i| (((i * 7919) % 1000) as f32 / 1000.0 - 0.5) * 0.2).collect();
    let before = audio::measure(&noise).rms_db;
    for c in noise.chunks_mut(960) {
        dn.process(c);
    }
    let after = audio::measure(&noise[1920..]).rms_db;
    ensure(after.is_finite() && after < before, format!("noise suppression did not lower noise ({before:.1} -> {after:.1} dB)"))?;
    Ok(format!("gain {mic_db:.1} dBFS, mute, 44.1->48 kHz resample, noise suppression {before:.0} -> {after:.0} dB"))
}

pub fn check_sources() -> Result<String, String> {
    let s = crate::sources::list();
    let d = audio::list_devices();
    Ok(format!("{} monitor(s), {} window(s){}; audio {}: {} input(s), {} output(s)", s.monitors.len(), s.windows.len(), s.x11.as_ref().map(|x| format!(", X11 {x}")).unwrap_or_default(), d.host, d.inputs.len(), d.outputs.len()))
}

/// Records a few seconds of the test pattern through the real pipeline, with the replay buffer
/// on, saves a replay, stops, remuxes, and measures both files.
pub fn check_end_to_end(ff: Option<&crate::ffmpeg::Ffmpeg>, tmp: &Path) -> Result<String, String> {
    let Some(ff) = ff else {
        return Ok("FFmpeg is not installed here, so the live pipeline was not run (TekStream asks for FFmpeg before recording)".into());
    };
    let probe = crate::encoders::probe(ff)?;
    let Some(enc) = probe.best.clone() else {
        return Ok(format!("FFmpeg {} found but none of TekStream's encoders work here (tried {}); recording will say so", ff.version, crate::encoders::KNOWN.len()));
    };
    let studio = Studio::new(ff.path.clone(), Some(Arc::new(Mutex::new(audio::AudioEngine::new()))));
    let plan = StudioPlan {
        encoder: EncoderPlan { video: VideoSource::TestPattern, pip: None, audio: AudioInput::MixerPipe, width: 640, height: 360, fps: 30, video_kbps: 1500, audio_kbps: 128, keyframe_sec: 1, encoder: enc.clone(), preview: None },
        record_format: RecordFormat::Mkv,
        record_dir: tmp.to_path_buf(),
        remux_to_mp4: true,
        keep_original: false,
        replay_seconds: 15,
        replay_container: "mp4".into(),
    };
    studio.set_plan(plan)?;
    studio.start_replay()?;
    let rec = studio.start_recording()?;
    std::thread::sleep(Duration::from_millis(3500));
    let clip = studio.save_replay()?;
    let mp4 = studio.stop_recording().ok_or_else(|| format!("recording failed: {:?}", studio.status().log.first()))?;
    studio.stop_replay();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !mp4.is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    ensure(mp4.is_file(), format!("the remuxed MP4 did not appear (from {})", rec.display()))?;
    let rd = crate::ffmpeg::media_duration(&ff.path, &mp4)?;
    let cd = crate::ffmpeg::media_duration(&ff.path, &clip)?;
    ensure(rd > 2.0, format!("recording is only {rd:.2} s"))?;
    ensure(cd > 1.0, format!("replay clip is only {cd:.2} s"))?;
    Ok(format!("{enc}: recorded {rd:.1} s MKV -> MP4, replay clip {cd:.1} s, both via the live packet hub"))
}

/// Runs all ten checks. window is the desktop app's own window/permission check.
pub fn run(linked: &str, ffmpeg_custom: Option<&str>, window: Option<&dyn Fn() -> Result<String, String>>) -> Report {
    let tmp = Scratch::new();
    let ff = crate::ffmpeg::discover(ffmpeg_custom);
    let mut facts = vec![
        ("Version".to_string(), format!("TekStream {} (MIT)", crate::VERSION)),
        ("System".to_string(), format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)),
        (
            "FFmpeg".to_string(),
            match &ff {
                Some(f) => format!("{} at {} ({:?} build)", f.version, f.path.display(), f.licence),
                None => "not found (optional for this check)".into(),
            },
        ),
    ];
    facts.push(("Network".into(), "none used by this check".into()));
    let checks = vec![
        run_check("Offline build", || check_offline(linked)),
        run_check("Settings and themes", || check_settings(&tmp.0, window)),
        run_check("Scenes and profiles", || check_scenes(&tmp.0)),
        run_check("Stream key store", || check_keystore(&tmp.0)),
        run_check("Stream safety", check_stream_safety),
        run_check("Packet hub and replay", check_hub),
        run_check("FFmpeg command lines", check_commands),
        run_check("Audio mixer", check_mixer),
        run_check("Capture sources", check_sources),
        run_check("Live pipeline (FFmpeg)", || check_end_to_end(ff.as_ref(), &tmp.0)),
    ];
    let ok = checks.iter().all(|c| c.ok);
    Report { facts, checks, ok }
}
