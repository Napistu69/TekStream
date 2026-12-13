//! tekstream-cli: TekStream's engine from the command line. Offline; FFmpeg runs as a separate
//! program. The binary is "tekstream-cli" so it never collides with "TekStream.exe" on Windows,
//! where file names ignore upper and lower case.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tekstream_core::audio::AudioEngine;
use tekstream_core::credentials;
use tekstream_core::encoders;
use tekstream_core::ffmpeg::{self, Ffmpeg};
use tekstream_core::pipeline::{AudioInput, EncoderPlan};
use tekstream_core::preflight::{self, Level};
use tekstream_core::scene::{default_video_dir, Corner, Pip, PipSource, RecordFormat};
use tekstream_core::sources::{self, VideoSource};
use tekstream_core::studio::{StreamState, Studio, StudioPlan};
use tekstream_core::stream;

const LINKED: &str = include_str!(concat!(env!("OUT_DIR"), "/linked-crates.txt"));

const HELP: &str = "tekstream-cli - TekStream from the command line (offline; uses your FFmpeg)

USAGE:
  tekstream-cli diagnose  [--ffmpeg PATH]          10-point self-check (exit 0 = all passed)
  tekstream-cli probe     [--ffmpeg PATH] [--json] find FFmpeg and test every video encoder
  tekstream-cli sources   [--json]                 list monitors, windows, sound devices, webcams
  tekstream-cli preflight [options] [--json]       check a setup before recording or streaming
  tekstream-cli record    --seconds N [options]    record (and optionally stream) for N seconds
  tekstream-cli remux     INPUT [OUTPUT.mp4]       copy a recording into an MP4 (no re-encode)
  tekstream-cli --version | --help

OPTIONS (preflight and record):
  --source SPEC      test | monitor:N | window:HWND | window:TITLE | x11[:DISPLAY]   (default test)
  --out DIR          output folder (default Videos/TekStream)
  --encoder ID       auto (default) or e.g. h264_nvenc, h264_qsv, h264_amf, h264_mf, libopenh264, libsvtav1
  --size WxH         canvas size (default 1280x720)      --fps N (default 30)   --kbps N (default 4000)
  --format mkv|fmp4  recording container (default mkv)   --no-remux   --keep-original
  --audio MODE       none | tone | silence | devices (default silence; devices = default mic + desktop)
  --pip IMAGE        picture-in-picture image            --pip-corner tl|tr|bl|br   --pip-scale PCT
  --replay SECONDS   keep a replay buffer (15/30/60/120) and save it at the end
  --stream-server URL   also go live (rtmp:// or rtmps://); the key comes from the TEKSTREAM_STREAM_KEY
                        environment variable or --key-profile NAME (system key store)
  --ffmpeg PATH      use this ffmpeg instead of searching
";

struct Args {
    rest: Vec<String>,
}

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        if let Some(i) = self.rest.iter().position(|a| a == name) {
            self.rest.remove(i);
            true
        } else {
            false
        }
    }
    fn value(&mut self, name: &str) -> Result<Option<String>, String> {
        if let Some(i) = self.rest.iter().position(|a| a == name) {
            if i + 1 >= self.rest.len() {
                return Err(format!("{name} needs a value"));
            }
            let v = self.rest.remove(i + 1);
            self.rest.remove(i);
            Ok(Some(v))
        } else {
            Ok(None)
        }
    }
    fn finish(&self) -> Result<(), String> {
        match self.rest.first() {
            Some(x) => Err(format!("unknown argument: {x} (see --help)")),
            None => Ok(()),
        }
    }
}

fn need_ffmpeg(custom: Option<&str>) -> Result<Ffmpeg, String> {
    ffmpeg::discover(custom).ok_or_else(|| "FFmpeg was not found. Install it (LGPL builds recommended), put it next to tekstream-cli, or pass --ffmpeg PATH.".to_string())
}

fn parse_source(spec: &str) -> Result<VideoSource, String> {
    let (kind, arg) = spec.split_once(':').map(|(a, b)| (a, Some(b))).unwrap_or((spec, None));
    match kind {
        "test" => Ok(VideoSource::TestPattern),
        "monitor" => {
            let n: usize = arg.ok_or("monitor:N needs a number")?.parse().map_err(|_| "monitor:N needs a number")?;
            let list = sources::list();
            let m = list.monitors.get(n.saturating_sub(1)).ok_or_else(|| format!("there is no monitor {n} ({} found)", list.monitors.len()))?;
            Ok(VideoSource::Monitor { name: m.name.clone(), x: m.x, y: m.y, width: m.width, height: m.height })
        }
        "window" => {
            let a = arg.ok_or("window: needs a handle or title")?;
            let list = sources::list();
            let hwnd = a.strip_prefix("0x").and_then(|h| u64::from_str_radix(h, 16).ok()).or_else(|| a.parse().ok());
            let w = list.windows.iter().find(|w| Some(w.hwnd) == hwnd || w.title == a).ok_or_else(|| format!("no open window matches {a}"))?;
            Ok(VideoSource::Window { hwnd: w.hwnd, title: w.title.clone() })
        }
        "x11" => Ok(VideoSource::X11 { display: arg.map(|d| format!(":{}", d.trim_start_matches(':'))).or_else(|| std::env::var("DISPLAY").ok()).ok_or("no X11 display")? }),
        _ => Err(format!("unknown source {spec}")),
    }
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once(['x', 'X']).ok_or("size must look like 1920x1080")?;
    Ok((w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?))
}

fn print_json(v: &impl tekstream_core::serde::Serialize) {
    println!("{}", tekstream_core::serde_json::to_string_pretty(v).unwrap_or_default());
}

fn diagnose(mut a: Args) -> Result<i32, String> {
    let ff = a.value("--ffmpeg")?;
    a.finish()?;
    let r = tekstream_core::diagnose::run(LINKED, ff.as_deref(), None);
    println!("{}", r.to_text());
    Ok(if r.ok { 0 } else { 1 })
}

fn probe(mut a: Args) -> Result<i32, String> {
    let custom = a.value("--ffmpeg")?;
    let json = a.flag("--json");
    a.finish()?;
    let ff = need_ffmpeg(custom.as_deref())?;
    let rep = encoders::probe(&ff)?;
    if json {
        print_json(&tekstream_core::serde_json::json!({ "ffmpeg": ff, "encoders": rep }));
        return Ok(0);
    }
    println!("FFmpeg {} at {} ({:?} build)", ff.version, ff.path.display(), ff.licence);
    for r in &rep.results {
        println!("  {} {:<12} {:<32} {}", if r.works { "OK  " } else { " -- " }, r.id, r.label, r.detail);
    }
    match &rep.best {
        Some(b) => println!("Best encoder: {b}"),
        None => println!("No working encoder found."),
    }
    Ok(if rep.best.is_some() { 0 } else { 2 })
}

fn list_sources(mut a: Args) -> Result<i32, String> {
    let json = a.flag("--json");
    let custom = a.value("--ffmpeg")?;
    a.finish()?;
    let s = sources::list();
    let audio = tekstream_core::audio::list_devices();
    let ff = ffmpeg::discover(custom.as_deref());
    let cams = sources::webcams(ff.as_ref().map(|f| f.path.as_path()));
    if json {
        print_json(&tekstream_core::serde_json::json!({ "video": s, "audio": audio, "webcams": cams }));
        return Ok(0);
    }
    println!("Video sources ({})", s.note);
    println!("  test               Test pattern");
    for (i, m) in s.monitors.iter().enumerate() {
        println!("  monitor:{:<10} {} at {},{} {}x{}", i + 1, m.name, m.x, m.y, m.width, m.height);
    }
    if let Some(d) = &s.x11 {
        println!("  x11:{:<14} whole X11 screen", d.trim_start_matches(':'));
    }
    for w in &s.windows {
        println!("  window:0x{:<8x} {}", w.hwnd, w.title);
    }
    println!("Sound ({}):", audio.host);
    for d in &audio.inputs {
        println!("  mic      {}{} ({} ch, {} Hz)", if d.is_default { "* " } else { "" }, d.name, d.channels, d.sample_rate);
    }
    for d in &audio.outputs {
        println!("  desktop  {}{} ({} ch, {} Hz){}", if d.is_default { "* " } else { "" }, d.name, d.channels, d.sample_rate, if audio.loopback_supported { "" } else { " (loopback is Windows-only in v0.1)" });
    }
    println!("Webcams: {}", if cams.is_empty() { "none found".to_string() } else { cams.iter().map(|c| c.label.clone()).collect::<Vec<_>>().join(", ") });
    Ok(0)
}

struct Setup {
    ff: Ffmpeg,
    probe: encoders::ProbeReport,
    plan: StudioPlan,
    encoder_setting: String,
    stream_server: Option<String>,
    key: Option<String>,
    audio_mode: String,
}

fn setup(a: &mut Args) -> Result<Setup, String> {
    let custom = a.value("--ffmpeg")?;
    let source = parse_source(&a.value("--source")?.unwrap_or_else(|| "test".into()))?;
    let out = a.value("--out")?.map(PathBuf::from).unwrap_or_else(default_video_dir);
    let encoder_setting = a.value("--encoder")?.unwrap_or_else(|| "auto".into());
    let (w, h) = parse_size(&a.value("--size")?.unwrap_or_else(|| "1280x720".into()))?;
    let fps: u32 = a.value("--fps")?.unwrap_or_else(|| "30".into()).parse().map_err(|_| "bad --fps")?;
    let kbps: u32 = a.value("--kbps")?.unwrap_or_else(|| "4000".into()).parse().map_err(|_| "bad --kbps")?;
    let format = match a.value("--format")?.as_deref().unwrap_or("mkv") {
        "mkv" => RecordFormat::Mkv,
        "fmp4" | "mp4" => RecordFormat::FragmentedMp4,
        x => return Err(format!("unknown format {x}")),
    };
    let no_remux = a.flag("--no-remux");
    let keep = a.flag("--keep-original");
    let audio_mode = a.value("--audio")?.unwrap_or_else(|| "silence".into());
    let audio = match audio_mode.as_str() {
        "none" => AudioInput::None,
        "tone" => AudioInput::TestTone,
        "silence" | "devices" => AudioInput::MixerPipe,
        x => return Err(format!("unknown audio mode {x}")),
    };
    let pip = match a.value("--pip")? {
        Some(p) => {
            let corner = match a.value("--pip-corner")?.as_deref().unwrap_or("br") {
                "tl" => Corner::TopLeft,
                "tr" => Corner::TopRight,
                "bl" => Corner::BottomLeft,
                _ => Corner::BottomRight,
            };
            let scale: u32 = a.value("--pip-scale")?.unwrap_or_else(|| "25".into()).parse().map_err(|_| "bad --pip-scale")?;
            Some(Pip { enabled: true, source: PipSource::Image { path: p }, corner, scale_pct: scale, opacity_pct: 100, margin_px: 24 }.normalized())
        }
        None => None,
    };
    let replay: u32 = a.value("--replay")?.map(|v| v.parse().map_err(|_| "bad --replay")).transpose()?.unwrap_or(0);
    let stream_server = a.value("--stream-server")?;
    let key_profile = a.value("--key-profile")?;
    let key = match (&stream_server, key_profile) {
        (None, _) => None,
        (Some(_), Some(p)) => {
            let data = std::env::temp_dir().join("TekStream");
            credentials::system_store(&data).get(&p)?
        }
        (Some(_), None) => std::env::var("TEKSTREAM_STREAM_KEY").ok(),
    };
    let ff = need_ffmpeg(custom.as_deref())?;
    let probe = encoders::probe(&ff)?;
    let enc = preflight::resolve_encoder(&encoder_setting, Some(&probe)).unwrap_or_default();
    let plan = StudioPlan {
        encoder: EncoderPlan { video: source, pip, audio, width: w, height: h, fps, video_kbps: kbps, audio_kbps: 160, keyframe_sec: 2, encoder: enc, preview: None },
        record_format: format,
        record_dir: out,
        remux_to_mp4: !no_remux,
        keep_original: keep,
        replay_seconds: if replay == 0 { 30 } else { replay },
        replay_container: "mp4".into(),
    };
    let _ = replay;
    Ok(Setup { ff, probe, plan, encoder_setting, stream_server, key, audio_mode })
}

fn run_preflight(s: &Setup) -> preflight::Report {
    let list = sources::list();
    let key_present = s.key.as_deref().is_some_and(|k| !k.trim().is_empty());
    let stream = s.stream_server.as_deref().map(|srv| preflight::StreamInput { platform: "custom", server: srv, key_present });
    preflight::run(&preflight::Input {
        ffmpeg: Some(&s.ff),
        probe: Some(&s.probe),
        encoder: &s.encoder_setting,
        video: &s.plan.encoder.video,
        pip: s.plan.encoder.pip.as_ref(),
        sources: Some(&list),
        webcams: None,
        output_dir: &s.plan.record_dir,
        video_kbps: s.plan.encoder.video_kbps,
        audio_kbps: s.plan.encoder.audio_kbps,
        stream,
    })
}

fn print_preflight(r: &preflight::Report) {
    for i in &r.items {
        let tag = match i.level {
            Level::Pass => "PASS",
            Level::Warn => "WARN",
            Level::Fail => "FAIL",
        };
        println!("{tag}  {:<15} {}", i.name, i.detail);
    }
    println!("PRE-FLIGHT: {}", if r.ok { "READY" } else { "NOT READY" });
}

fn cmd_preflight(mut a: Args) -> Result<i32, String> {
    let json = a.flag("--json");
    let s = setup(&mut a)?;
    a.finish()?;
    let r = run_preflight(&s);
    if json {
        print_json(&r);
    } else {
        print_preflight(&r);
    }
    Ok(if r.ok { 0 } else { 1 })
}

fn record(mut a: Args) -> Result<i32, String> {
    let seconds: f64 = a.value("--seconds")?.ok_or("record needs --seconds N")?.parse().map_err(|_| "bad --seconds")?;
    let want_replay = a.rest.iter().any(|x| x == "--replay");
    let s = setup(&mut a)?;
    a.finish()?;
    let pf = run_preflight(&s);
    print_preflight(&pf);
    if !pf.ok {
        return Ok(1);
    }
    let engine = Arc::new(Mutex::new(AudioEngine::new()));
    if s.audio_mode == "devices" {
        engine.lock().unwrap().set_devices(Some("default"), Some("default"));
        for p in engine.lock().unwrap().meters().problems {
            eprintln!("note: {p}");
        }
    }
    let studio = Studio::new(s.ff.path.clone(), Some(engine.clone()));
    studio.set_plan(s.plan.clone())?;
    if want_replay {
        studio.start_replay()?;
    }
    let path = studio.start_recording()?;
    println!("Recording to {}", path.display());
    if let Some(server) = &s.stream_server {
        let key = s.key.clone().unwrap_or_default();
        let url = stream::full_url(server, &key)?;
        studio.start_stream(&url, &key)?;
    }
    let start = Instant::now();
    let mut last = Instant::now();
    while start.elapsed().as_secs_f64() < seconds {
        std::thread::sleep(Duration::from_millis(200));
        let st = studio.status();
        if !st.encoder_running {
            for l in st.log.iter().take(3) {
                eprintln!("{}: {}", l.level, l.text);
            }
            return Err("the encoder stopped early".into());
        }
        if last.elapsed() > Duration::from_secs(1) {
            last = Instant::now();
            let p = &st.progress;
            let live = match &st.stream {
                StreamState::Off => String::new(),
                StreamState::Connecting { attempt } => format!(" | stream: connecting (try {})", attempt + 1),
                StreamState::Live { .. } => " | stream: LIVE".into(),
                StreamState::Reconnecting { attempt, retry_in_s } => format!(" | stream: reconnecting #{attempt} in {retry_in_s:.0}s"),
            };
            println!("[{}] {} | {:.0} fps | {:.0} kbps | dropped {}{}", st.badges.join(" "), tekstream_core::util::clock(start.elapsed().as_secs_f64()), p.fps, p.bitrate_kbps, p.drop_frames, live);
        }
    }
    if want_replay {
        match studio.save_replay() {
            Ok(p) => println!("Replay saved: {}", p.display()),
            Err(e) => eprintln!("Replay not saved: {e}"),
        }
    }
    studio.stop_stream();
    let final_path = match studio.stop_recording() {
        Some(p) => p,
        None => {
            for l in studio.status().log.iter().rev() {
                eprintln!("{:<5} {}", l.level, l.text);
            }
            return Err("the recording failed".into());
        }
    };
    studio.stop_replay();
    // Wait for the MP4 remux to finish.
    let deadline = Instant::now() + Duration::from_secs(120);
    while !final_path.is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let st = studio.status();
    for l in st.log.iter().rev() {
        println!("{:<5} {}", l.level, l.text);
    }
    if !final_path.is_file() {
        return Err(format!("{} was not written", final_path.display()));
    }
    let d = ffmpeg::media_duration(&s.ff.path, &final_path).unwrap_or(0.0);
    println!("Saved {} ({:.1} s)", final_path.display(), d);
    Ok(0)
}

fn remux(mut a: Args) -> Result<i32, String> {
    let custom = a.value("--ffmpeg")?;
    let input = if a.rest.is_empty() { return Err("remux needs an input file".into()) } else { PathBuf::from(a.rest.remove(0)) };
    let output = if a.rest.is_empty() { input.with_extension("mp4") } else { PathBuf::from(a.rest.remove(0)) };
    a.finish()?;
    if !input.is_file() {
        return Err(format!("{} does not exist", input.display()));
    }
    if output == input {
        return Err("the output would overwrite the input; give another name".into());
    }
    if output.exists() {
        return Err(format!("{} already exists; TekStream never overwrites files", output.display()));
    }
    let ff = need_ffmpeg(custom.as_deref())?;
    let p = tekstream_core::pipeline::remux_to(&ff.path, &input, &output)?;
    let d = ffmpeg::media_duration(&ff.path, &p).unwrap_or(0.0);
    println!("Remuxed {} -> {} ({:.1} s)", input.display(), p.display(), d);
    Ok(0)
}

fn main() {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() || argv.iter().any(|a| a == "--help" || a == "-h" || a == "help") {
        print!("{HELP}");
        return;
    }
    if argv.iter().any(|a| a == "--version" || a == "-V") {
        println!("tekstream-cli {}", tekstream_core::VERSION);
        return;
    }
    let cmd = argv.remove(0);
    let a = Args { rest: argv };
    let r = match cmd.as_str() {
        "diagnose" => diagnose(a),
        "probe" => probe(a),
        "sources" => list_sources(a),
        "preflight" => cmd_preflight(a),
        "record" => record(a),
        "remux" => remux(a),
        other => Err(format!("unknown command {other} (see --help)")),
    };
    match r {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("error: {}", stream::redact_urls(&e));
            std::process::exit(2);
        }
    }
}
