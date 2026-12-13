//! Unit tests for the TekStream engine (no FFmpeg needed). FFmpeg end-to-end tests live in
//! tests/pipeline_e2e.rs and skip themselves when FFmpeg is missing.
use std::path::Path;

use tekstream_core::audio::{self, ChannelId, ChannelSettings, MixerCore, Resampler};
use tekstream_core::credentials::{self, FileStore, KeyStore, MemoryStore};
use tekstream_core::encoders::{self, Codec};
use tekstream_core::ffmpeg::{self, BuildLicence};
use tekstream_core::flv::{self, Demuxer, JoinGate};
use tekstream_core::linked_names::{forbidden_in, linked_names};
use tekstream_core::pipeline::{self, AudioInput, EncoderPlan, PreviewOut};
use tekstream_core::preflight::{self, Level};
use tekstream_core::progress::{is_progress_line, ProgressParser};
use tekstream_core::replay::ReplayRing;
use tekstream_core::scene::{self, Corner, Pip, PipSource, Profile, RecordFormat, Scene, SceneCollection};
use tekstream_core::settings::{self, Settings, THEMES};
use tekstream_core::sources::{self, VideoSource};
use tekstream_core::stream::{self, Redactor, MASK};
use tekstream_core::util;

// ---------- target-filtered linked-crate checker ----------

fn metadata(nodes: &str) -> String {
    format!(
        r#"{{"packages":[
          {{"id":"cli 0.1.0","name":"tekstream-cli"}},{{"id":"core 0.1.0","name":"tekstream-core"}},
          {{"id":"serde 1.0","name":"serde"}},{{"id":"tempfile 3","name":"tempfile"}},{{"id":"cc 1","name":"cc"}},
          {{"id":"reqwest 0.12","name":"reqwest"}},{{"id":"windows 0.62","name":"windows"}},{{"id":"alsa 0.9","name":"alsa"}}],
          "resolve":{{"nodes":[{nodes}]}}}}"#
    )
}

const NORMAL: &str = r#"[{"kind":null,"target":null}]"#;

fn dep(pkg: &str, kinds: &str) -> String {
    format!(r#"{{"name":"x","pkg":"{pkg}","dep_kinds":{kinds}}}"#)
}

#[test]
fn linked_names_follow_only_normal_deps_on_the_filtered_target() {
    // As cargo metadata --filter-platform x86_64-pc-windows-msvc shows it: alsa is a Linux-only
    // dependency, so it has no edge and no node; reqwest is only a dev-dependency.
    let nodes = [
        format!(r#"{{"id":"cli 0.1.0","deps":[{},{},{}]}}"#, dep("core 0.1.0", NORMAL), dep("tempfile 3", r#"[{"kind":"dev","target":null}]"#), dep("cc 1", r#"[{"kind":"build","target":null}]"#)),
        format!(r#"{{"id":"core 0.1.0","deps":[{},{},{}]}}"#, dep("serde 1.0", NORMAL), dep("windows 0.62", NORMAL), dep("reqwest 0.12", r#"[{"kind":"dev","target":null}]"#)),
        r#"{"id":"serde 1.0","deps":[]}"#.to_string(),
        r#"{"id":"windows 0.62","deps":[]}"#.to_string(),
    ]
    .join(",");
    let names = linked_names(metadata(&nodes).as_bytes(), "tekstream-cli").unwrap();
    assert_eq!(names, vec!["serde", "tekstream-cli", "tekstream-core", "windows"]);
    assert!(forbidden_in(&names).is_empty());
}

#[test]
fn linked_names_catch_a_forbidden_runtime_crate() {
    let nodes = [
        format!(r#"{{"id":"cli 0.1.0","deps":[{}]}}"#, dep("core 0.1.0", NORMAL)),
        format!(r#"{{"id":"core 0.1.0","deps":[{},{}]}}"#, dep("serde 1.0", NORMAL), dep("reqwest 0.12", NORMAL)),
        r#"{"id":"serde 1.0","deps":[]}"#.to_string(),
        r#"{"id":"reqwest 0.12","deps":[]}"#.to_string(),
    ]
    .join(",");
    let names = linked_names(metadata(&nodes).as_bytes(), "tekstream-cli").unwrap();
    assert_eq!(forbidden_in(&names), vec!["reqwest".to_string()]);
}

#[test]
fn linked_names_reject_bad_input() {
    assert!(linked_names(b"not json", "tekstream-cli").is_err());
    assert!(linked_names(metadata("").as_bytes(), "nope").is_err());
}

/// The real thing: this workspace, filtered for Windows and for Linux.
#[test]
fn real_cargo_metadata_is_target_filtered() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let win = tekstream_core::linked_names::metadata_linked_names(&manifest, "x86_64-pc-windows-msvc", "tekstream-core").unwrap();
    let lin = tekstream_core::linked_names::metadata_linked_names(&manifest, "x86_64-unknown-linux-gnu", "tekstream-core").unwrap();
    assert!(win.iter().any(|n| n == "windows"), "the windows crate is linked on Windows");
    assert!(!win.iter().any(|n| n == "alsa" || n == "alsa-sys"), "ALSA must not appear in the Windows list: {win:?}");
    assert!(lin.iter().any(|n| n == "alsa" || n == "alsa-sys"), "ALSA is linked on Linux");
    assert!(!lin.iter().any(|n| n == "windows"), "the windows crate must not appear in the Linux list");
    assert!(forbidden_in(&win).is_empty() && forbidden_in(&lin).is_empty());
    assert!(!win.iter().any(|n| tekstream_core::encoders::NEVER.contains(&n.as_str())));
}

// ---------- FFmpeg text parsing and encoders ----------

#[test]
fn ffmpeg_version_licence_and_lists_parse() {
    assert_eq!(ffmpeg::parse_version("ffmpeg version 9.1-lgpl-full Copyright (c) 2000-2026").as_deref(), Some("9.1-lgpl-full"));
    assert_eq!(ffmpeg::parse_version("something else"), None);
    assert_eq!(ffmpeg::parse_licence("configuration: --enable-version3 --disable-libx264 --enable-libopenh264"), BuildLicence::Lgpl);
    assert_eq!(ffmpeg::parse_licence("configuration: --enable-gpl --enable-libx264"), BuildLicence::Gpl);
    assert_eq!(ffmpeg::parse_licence("configuration: --enable-gpl --enable-nonfree"), BuildLicence::Nonfree);
    let enc = "Encoders:\n V..... = Video\n ------\n V....D h264_nvenc           NVIDIA NVENC H.264 encoder (codec h264)\n V..... libsvtav1            SVT-AV1\n A....D aac                  AAC\n";
    assert_eq!(ffmpeg::parse_encoder_list(enc), vec!["h264_nvenc", "libsvtav1", "aac"]);
    assert_eq!(ffmpeg::parse_filter_list(" T.C overlay           VV->V      Overlay\n ... amix   N->A  x\n"), vec!["overlay", "amix"]);
    assert_eq!(ffmpeg::parse_clock("00:01:02.50"), Some(62.5));
    assert_eq!(ffmpeg::parse_clock("bad"), None);
    let c = ffmpeg::candidates(Some("  /opt/ff/bin/ffmpeg  "));
    assert_eq!(c[0], Path::new("/opt/ff/bin/ffmpeg"));
}

#[test]
fn encoder_choice_prefers_hardware_h264_and_never_gpl() {
    assert_eq!(encoders::pick_best(&["libsvtav1", "h264_mf", "h264_nvenc"]).as_deref(), Some("h264_nvenc"));
    assert_eq!(encoders::pick_best(&["libsvtav1", "h264_amf", "h264_qsv"]).as_deref(), Some("h264_qsv"));
    assert_eq!(encoders::pick_best(&["libsvtav1", "hevc_nvenc"]).as_deref(), Some("hevc_nvenc"));
    assert_eq!(encoders::pick_best(&["libx264"]), None);
    assert_eq!(encoders::KNOWN.len(), 8);
    for id in ["h264_nvenc", "hevc_nvenc", "av1_nvenc", "h264_qsv", "h264_amf", "h264_mf", "libopenh264", "libsvtav1"] {
        let e = encoders::info(id).unwrap();
        let a = encoders::video_args(id, 6000, 60, 2).join(" ");
        assert!(a.starts_with(&format!("-c:v {id}")), "{a}");
        assert!(a.contains("-b:v 6000k") && a.contains("-g 120"), "{id}: {a}");
        assert_eq!(e.codec == Codec::H264, e.stream_everywhere, "{id}");
    }
    assert!(encoders::video_args("h264_qsv", 1000, 30, 2).join(" ").contains("-pix_fmt nv12"));
    assert!(encoders::video_args("libopenh264", 1000, 30, 2).join(" ").contains("-pix_fmt yuv420p"));
    let p: Vec<String> = encoders::probe_args("h264_amf").iter().map(|x| x.to_string_lossy().into_owned()).collect();
    assert!(p.contains(&"null".to_string()) && p.contains(&"h264_amf".to_string()) && p.contains(&"-nostdin".to_string()));
    for n in encoders::NEVER {
        assert!(encoders::info(n).is_none());
    }
}

#[test]
fn progress_blocks_parse() {
    let mut p = ProgressParser::default();
    let lines = ["frame=120", "fps=59.94", "bitrate=5987.3kbits/s", "total_size=1048576", "out_time_us=2000000", "dup_frames=1", "drop_frames=3", "speed=1.00x", "progress=continue"];
    let mut out = None;
    for l in lines {
        assert!(is_progress_line(l));
        out = p.feed(l).or(out);
    }
    let o = out.unwrap();
    assert_eq!((o.frame, o.drop_frames, o.dup_frames, o.out_time_ms, o.total_size), (120, 3, 1, 2000, 1048576));
    assert!((o.fps - 59.94).abs() < 1e-9 && (o.bitrate_kbps - 5987.3).abs() < 1e-9 && (o.speed - 1.0).abs() < 1e-9 && !o.ended);
    assert!(p.feed("progress=end").unwrap().ended);
    assert!(!is_progress_line("[flv @ 0x1] Failed to update header"));
}

// ---------- FLV hub and replay ----------

#[test]
fn flv_keyframes_and_sequence_headers_are_recognised() {
    let avc_seq = flv::make_tag(flv::TAG_VIDEO, 0, &[0x17, 0x00, 0, 0, 0]);
    let avc_key = flv::make_tag(flv::TAG_VIDEO, 0, &[0x17, 0x01, 0, 0, 0, 1]);
    let avc_inter = flv::make_tag(flv::TAG_VIDEO, 33, &[0x27, 0x01, 0, 0, 0, 1]);
    let ex_seq = flv::make_tag(flv::TAG_VIDEO, 0, &[0x90, b'a', b'v', b'0', b'1', 1]); // Enhanced RTMP SequenceStart, key
    let ex_key = flv::make_tag(flv::TAG_VIDEO, 0, &[0x91, b'a', b'v', b'0', b'1', 1]); // CodedFrames, key
    let ex_inter = flv::make_tag(flv::TAG_VIDEO, 0, &[0xA1, b'a', b'v', b'0', b'1', 1]);
    let aac_seq = flv::make_tag(flv::TAG_AUDIO, 0, &[0xAF, 0x00, 0x11, 0x90]);
    let aac = flv::make_tag(flv::TAG_AUDIO, 0, &[0xAF, 0x01, 1]);
    assert!(avc_seq.is_sequence_header() && !avc_seq.is_keyframe());
    assert!(avc_key.is_keyframe() && !avc_key.is_sequence_header());
    assert!(!avc_inter.is_keyframe());
    assert!(ex_seq.is_sequence_header() && !ex_seq.is_keyframe());
    assert!(ex_key.is_keyframe() && !ex_inter.is_keyframe());
    assert!(aac_seq.is_sequence_header() && !aac.is_sequence_header() && !aac.is_keyframe());
    let t = avc_key.with_timestamp(0x0123_4567);
    assert_eq!(t.timestamp_ms, 0x0123_4567);
    let mut d = Demuxer::new();
    let mut bytes = flv::file_header(true, true);
    bytes.extend_from_slice(&t.bytes);
    assert_eq!(d.feed(&bytes).unwrap()[0].timestamp_ms, 0x0123_4567, "extended timestamp byte read back");
    assert!(Demuxer::new().feed(b"NOTFLV-and-more-bytes").is_err());
}

#[test]
fn demuxer_handles_byte_by_byte_input_and_caches_startup() {
    let data = tekstream_core::diagnose::synthetic_flv(3);
    let mut d = Demuxer::new();
    let mut n = 0;
    for b in &data {
        n += d.feed(std::slice::from_ref(b)).unwrap().len();
    }
    assert_eq!(d.startup_tags().len(), 3);
    assert!(n > 3 * 30);
    // A newer sequence header replaces the old one instead of piling up.
    d.feed(&flv::make_tag(flv::TAG_VIDEO, 5000, &[0x17, 0x00, 9, 9]).bytes).unwrap();
    assert_eq!(d.startup_tags().len(), 3);
    assert_eq!(d.startup_tags().iter().find(|t| t.kind == flv::TAG_VIDEO).unwrap().body()[2], 9);
}

#[test]
fn join_gate_starts_late_joiners_cleanly_and_recovers_after_drops() {
    let data = tekstream_core::diagnose::synthetic_flv(4);
    let mut d = Demuxer::new();
    let tags = d.feed(&data).unwrap();
    let mut g = JoinGate::new();
    let mut out = Vec::new();
    for t in tags.iter().skip(40) {
        out.extend(g.admit(&d, t, true));
    }
    assert!(out.starts_with(b"FLV"));
    let mut d2 = Demuxer::new();
    let got = d2.feed(&out).unwrap();
    assert_eq!(got.iter().take(3).filter(|t| t.kind == flv::TAG_SCRIPT || t.is_sequence_header()).count(), 3);
    let first_media = got.iter().find(|t| t.kind == flv::TAG_VIDEO && !t.is_sequence_header()).unwrap();
    assert!(first_media.is_keyframe());
    // After a drop, nothing passes until the next keyframe.
    g.dropped();
    let inter = tags.iter().find(|t| t.kind == flv::TAG_VIDEO && !t.is_keyframe() && !t.is_sequence_header()).unwrap();
    assert!(g.admit(&d, inter, true).is_empty());
    let key = tags.iter().rev().find(|t| t.is_keyframe()).unwrap();
    assert_eq!(g.admit(&d, key, true), key.bytes, "resumes on a keyframe without repeating the header");
}

#[test]
fn replay_ring_keeps_n_seconds_from_a_keyframe() {
    let data = tekstream_core::diagnose::synthetic_flv(70);
    let tags = Demuxer::new().feed(&data).unwrap();
    for secs in [15u32, 30, 60] {
        let mut r = ReplayRing::new(secs);
        for t in &tags {
            r.push(t.clone(), true);
        }
        let s = r.snapshot();
        assert!(s[0].is_keyframe(), "{secs}s ring starts on a keyframe");
        let held = r.held_seconds();
        assert!(held >= secs as f64 && held <= secs as f64 + 1.05, "{secs}s ring held {held}");
        assert_eq!(r.bytes(), s.iter().map(|t| t.bytes.len()).sum::<usize>());
    }
    let mut r = ReplayRing::new(15);
    r.push(tags.iter().find(|t| t.kind == flv::TAG_VIDEO && !t.is_keyframe() && !t.is_sequence_header()).unwrap().clone(), true);
    assert!(r.is_empty(), "never starts on a non-keyframe");
    let clip = flv::write_file(&flv::file_header(true, true), &[], &tags[100..200]);
    let back = Demuxer::new().feed(&clip).unwrap();
    assert_eq!(back[0].timestamp_ms, 0);
    assert_eq!(back.len(), 100);
}

// ---------- streaming safety ----------

#[test]
fn server_and_key_validation() {
    assert_eq!(stream::validate_server(" rtmp://live.twitch.tv/app/ ").unwrap(), "rtmp://live.twitch.tv/app");
    assert!(stream::validate_server("rtmps://a.rtmps.youtube.com:443/live2").is_ok());
    for bad in ["http://x/app", "rtmp://", "rtmp:///app", "srt://x:1", "rtmp://x/a b", "file:///etc/passwd"] {
        assert!(stream::validate_server(bad).is_err(), "{bad}");
    }
    assert!(stream::validate_key("abc def").is_err());
    assert_eq!(stream::validate_key("  live_1_x \n").unwrap(), "live_1_x");
    assert_eq!(stream::full_url("rtmp://h/app", "k123").unwrap(), "rtmp://h/app/k123");
    assert_eq!(stream::full_url("rtmp://h/app", "").unwrap(), "rtmp://h/app");
    assert_eq!(stream::PLATFORMS.iter().map(|p| p.id).collect::<Vec<_>>(), vec!["twitch", "youtube", "kick", "x", "rumble", "peertube", "custom"]);
}

#[test]
fn stream_keys_never_survive_redaction() {
    let key = "live_123456789_AbCdEfGhIjKlMnOp";
    let r = Redactor::new().with_secret(key);
    let samples = [
        format!("rtmp://live.twitch.tv/app/{key}: I/O error"),
        format!("Could not write header for output file #0 (incorrect codec parameters ?): {key}"),
        format!("\"rtmps://a.rtmps.youtube.com:443/live2/{key}\""),
        format!("Opening '{}' for writing", stream::full_url("rtmp://10.0.0.5:1935/live", key).unwrap()),
    ];
    for s in &samples {
        let out = r.redact(s);
        assert!(!out.contains(key), "{out}");
        assert!(out.contains(MASK), "{out}");
    }
    // Keys we were never told about are still hidden inside RTMP addresses.
    let out = stream::redact_urls("a rtmp://h:1935/app/SECRETKEY b rtmps://x/live2/OTHER?x=1 c");
    assert!(!out.contains("SECRETKEY") && !out.contains("OTHER"), "{out}");
    assert!(out.contains("rtmp://h:1935/app/") && out.contains("rtmps://x/live2/"));
    assert_eq!(stream::redact_urls("no urls here, rtmp is a word"), "no urls here, rtmp is a word");
    assert_eq!(stream::redact_urls("rtmp://host/app"), "rtmp://host/app");
    let short = Redactor::new().with_secret("ab");
    assert_eq!(short.redact("ab cab"), "ab cab", "very short keys do not blank normal words");
}

#[test]
fn reconnect_backoff_steps() {
    let v: Vec<u64> = (0..10).map(|a| stream::backoff(a).as_secs()).collect();
    assert_eq!(v, vec![1, 2, 4, 8, 16, 30, 30, 30, 30, 30]);
}

// ---------- key store, scenes, settings ----------

#[test]
fn key_stores_round_trip() {
    let m = MemoryStore::default();
    m.set("Main Profile", "secret-1").unwrap();
    assert_eq!(m.get("Main Profile").unwrap().as_deref(), Some("secret-1"));
    m.delete("Main Profile").unwrap();
    assert_eq!(m.get("Main Profile").unwrap(), None);
    let dir = tempfile::tempdir().unwrap();
    let f = FileStore { dir: dir.path().join("keys") };
    f.set("p", "secret-2").unwrap();
    assert_eq!(f.get("p").unwrap().as_deref(), Some("secret-2"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = std::fs::read_dir(dir.path().join("keys")).unwrap().next().unwrap().unwrap().path();
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    f.delete("p").unwrap();
    f.delete("p").unwrap();
    assert_eq!(f.get("p").unwrap(), None);
    assert_eq!(credentials::target_name("My Stream/../x"), "TekStream/stream-key/My_Stream____x");
    assert_eq!(credentials::target_name(""), "TekStream/stream-key/default");
}

#[test]
fn scenes_and_profiles_round_trip_without_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let key = "sk_live_should_never_be_saved";
    let col = SceneCollection {
        scenes: vec![
            Scene { name: "Desk".into(), video: VideoSource::Window { hwnd: 0x1234, title: "Game".into() }, pip: Some(Pip { enabled: true, source: PipSource::Webcam { id: "USB Camera".into() }, corner: Corner::BottomLeft, scale_pct: 99, opacity_pct: 1, margin_px: 9999 }) },
            Scene { name: "Screen".into(), video: VideoSource::X11 { display: ":0".into() }, pip: None },
        ],
        active: 7,
        ..Default::default()
    }
    .normalized();
    assert_eq!(col.active, 0);
    let pip = col.scenes[0].pip.as_ref().unwrap();
    assert_eq!((pip.scale_pct, pip.opacity_pct, pip.margin_px), (60, 10, 400));
    let p = dir.path().join(scene::SCENES_FILE);
    scene::save_json(&p, &col, &[key]).unwrap();
    assert_eq!(scene::load_json::<SceneCollection>(&p), col);
    let prof = Profile { name: "Main".into(), ..Profile::default() }.normalized();
    let pp = dir.path().join(scene::PROFILE_FILE);
    scene::save_json(&pp, &prof, &[key]).unwrap();
    let text = std::fs::read_to_string(&pp).unwrap();
    assert!(text.contains("\"keyRef\": \"TekStream/stream-key/Main\""));
    assert!(!text.contains(key));
    // A key typed into the file by hand is dropped on load and never saved again.
    let edited = text.replacen("\"keyRef\"", &format!("\"streamKey\": \"{key}\", \"keyRef\""), 1);
    std::fs::write(&pp, edited).unwrap();
    let back: Profile = scene::load_json(&pp);
    assert_eq!(back.clone().normalized(), prof);
    assert!(!scene::to_json_checked(&back, &[]).unwrap().contains(key));
    // And the guard refuses to write a file that would contain a known key.
    let mut leaky = prof.clone();
    leaky.stream.server = format!("rtmp://x/app/{key}");
    assert!(scene::save_json(&pp, &leaky, &[key]).is_err());
}

#[test]
fn profile_normalisation_clamps_and_refuses_gpl() {
    let mut p = Profile::default();
    p.output.width = 1921;
    p.output.height = 10;
    p.output.fps = 500;
    p.output.encoder = "libx264".into();
    p.replay.seconds = 31;
    p.replay.container = "avi".into();
    p.stream.platform = "myspace".into();
    p.audio.mic.gain_db = f32::NAN;
    let n = p.normalized();
    assert_eq!((n.output.width, n.output.height, n.output.fps), (1920, 90, 120));
    assert_eq!(n.output.encoder, "auto");
    assert_eq!((n.replay.seconds, n.replay.container.as_str(), n.stream.platform.as_str()), (30, "mp4", "custom"));
    assert_eq!(n.audio.mic.gain_db, 0.0);
    assert_eq!(n.recording.format, RecordFormat::Mkv);
}

#[test]
fn themes_are_ember_by_default_and_jungle_is_exact() {
    let d = Settings::default();
    assert_eq!(d.theme, "ember");
    assert_eq!(THEMES[0].label, "Ember");
    assert!(THEMES.iter().all(|t| !t.label.contains("TekTribe")));
    let j = THEMES[1];
    assert_eq!((j.label, j.text, j.accent, j.background, j.button), ("Jungle", "#ffffff", "#005500", "#00aa00", "#00ff7f"));
    assert!(!d.update_check, "update check is off by default");
    let s = Settings { theme: " TekTribe Ember ".into(), font_family: "Comic".into(), font_size: 3, preview_fps: 99, ..Default::default() };
    let n = s.normalized();
    assert_eq!((n.theme.as_str(), n.font_family.as_str(), n.font_size, n.preview_fps), ("ember", "Segoe UI", 11, 15));
    assert!(settings::valid_hotkey("Ctrl+Shift+F9") && settings::valid_hotkey("alt+R"));
    assert!(!settings::valid_hotkey("F9") && !settings::valid_hotkey("Ctrl+Shift") && !settings::valid_hotkey(""));
    let bad = Settings { hotkeys: settings::Hotkeys { record: "nope".into(), ..Default::default() }, ..Default::default() }.normalized();
    assert_eq!(bad.hotkeys.record, "Ctrl+Shift+F9");
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.json");
    let c = Settings { theme: "custom".into(), custom: settings::CustomColors { button: Some("#00FF7F".into()), text: Some("red".into()), ..Default::default() }, ..Default::default() }.normalized();
    assert_eq!(c.custom.button.as_deref(), Some("#00ff7f"));
    assert_eq!(c.custom.text, None);
    c.save(&p).unwrap();
    assert_eq!(Settings::load(&p), c);
    assert_eq!(Settings::load(&dir.path().join("missing.json")), Settings::default());
}

// ---------- pipelines ----------

fn plan() -> EncoderPlan {
    EncoderPlan {
        video: VideoSource::TestPattern,
        pip: None,
        audio: AudioInput::MixerPipe,
        width: 1280,
        height: 720,
        fps: 30,
        video_kbps: 4000,
        audio_kbps: 160,
        keyframe_sec: 2,
        encoder: "h264_qsv".into(),
        preview: None,
    }
}

#[test]
fn encoder_arguments_for_every_corner_and_preview() {
    for (corner, xy) in [(Corner::TopLeft, "x=10:y=10"), (Corner::TopRight, "x=W-w-10:y=10"), (Corner::BottomLeft, "x=10:y=H-h-10"), (Corner::BottomRight, "x=W-w-10:y=H-h-10")] {
        let p = EncoderPlan { pip: Some(Pip { enabled: true, source: PipSource::Image { path: "C:\\logo.png".into() }, corner, scale_pct: 25, opacity_pct: 50, margin_px: 10 }), ..plan() };
        let a = pipeline::encoder_args(&p).unwrap();
        let j = a.join(" ");
        assert!(j.contains(xy), "{corner:?}: {j}");
        assert!(j.contains("scale=320:-2") && j.contains("aa=0.50") && j.contains("-loop 1"), "{j}");
        assert!(a.contains(&"C:\\logo.png".to_string()), "a drive letter is a local file");
        assert!(j.contains("-map 2:a"), "the sound is input 2 when there is an overlay: {j}");
    }
    let off = EncoderPlan { pip: Some(Pip { enabled: false, source: PipSource::Image { path: "x.png".into() }, corner: Corner::TopLeft, scale_pct: 25, opacity_pct: 50, margin_px: 0 }), ..plan() };
    let j = pipeline::encoder_args(&off).unwrap().join(" ");
    assert!(!j.contains("overlay") && j.contains("-map 1:a"));
    let pv = EncoderPlan { preview: Some(PreviewOut { path: "/tmp/pv.jpg".into(), width: 641, fps: 4 }), audio: AudioInput::None, ..plan() };
    let a = pipeline::encoder_args(&pv).unwrap();
    let j = a.join(" ");
    assert!(j.contains("split=2[vout][pvin]") && j.contains("fps=4,scale=640:-2[pv]") && j.ends_with("-update 1 -atomic_writing 1 /tmp/pv.jpg"), "{j}");
    assert!(a.contains(&"-nostdin".to_string()) && !j.contains("-c:a"));
    let tone = pipeline::encoder_args(&EncoderPlan { audio: AudioInput::TestTone, ..plan() }).unwrap().join(" ");
    assert!(tone.contains("sine=frequency=440") && tone.contains("-c:a aac -b:a 160k"));
    assert!(pipeline::encoder_args(&EncoderPlan { encoder: "auto".into(), ..plan() }).is_err());
    assert!(pipeline::encoder_args(&EncoderPlan { encoder: "libx265".into(), ..plan() }).is_err());
    let bad_pip = EncoderPlan { pip: Some(Pip { enabled: true, source: PipSource::Image { path: "https://x/y.png".into() }, corner: Corner::TopLeft, scale_pct: 25, opacity_pct: 50, margin_px: 0 }), ..plan() };
    assert!(pipeline::encoder_args(&bad_pip).is_err(), "web addresses are refused as overlay files");
    let gif = EncoderPlan { pip: Some(Pip { enabled: true, source: PipSource::Image { path: "a.gif".into() }, corner: Corner::TopLeft, scale_pct: 25, opacity_pct: 50, margin_px: 0 }), ..plan() };
    assert!(pipeline::encoder_args(&gif).is_err());
}

#[test]
fn capture_sources_map_to_the_right_ffmpeg_inputs() {
    let m = VideoSource::Monitor { name: "Monitor 2".into(), x: 3840, y: -200, width: 3840, height: 2160 }.input_args(60, (1920, 1080)).unwrap().join(" ");
    assert!(m.contains("-f gdigrab -framerate 60") && m.contains("-offset_x 3840 -offset_y -200 -video_size 3840x2160 -i desktop"), "{m}");
    let w = VideoSource::Window { hwnd: 0xABC, title: "x".into() }.input_args(30, (0, 0)).unwrap().join(" ");
    assert!(w.ends_with("-i hwnd=0xabc"));
    let t = VideoSource::Window { hwnd: 0, title: "My Game".into() }.input_args(30, (0, 0)).unwrap();
    assert_eq!(t.last().unwrap(), "title=My Game");
    assert!(VideoSource::X11 { display: ":0".into() }.input_args(30, (0, 0)).unwrap().join(" ").contains("x11grab"));
    assert!(VideoSource::X11 { display: "evil".into() }.input_args(30, (0, 0)).is_err());
    assert!(VideoSource::Monitor { name: "z".into(), x: 0, y: 0, width: 0, height: 0 }.input_args(30, (0, 0)).is_err());
    assert!(VideoSource::TestPattern.input_args(30, (640, 360)).unwrap().join(" ").contains("testsrc2=size=640x360:rate=30"));
    let cams = sources::parse_dshow_video("[dshow @ 0x1] \"USB Camera\" (video)\n[dshow @ 0x1]   Alternative name \"@device\"\n[dshow @ 0x1] \"Microphone (Realtek)\" (audio)\n");
    assert_eq!(cams.len(), 1);
    assert_eq!(cams[0].id, "USB Camera");
    let list = sources::list();
    assert!(list.all()[0] == VideoSource::TestPattern);
}

#[test]
fn recorder_relay_and_remux_arguments() {
    let r = pipeline::recorder_args(Path::new("/v/a.mkv"), RecordFormat::Mkv).unwrap().join(" ");
    assert!(r.contains("-f flv -i pipe:0 -map 0 -c copy") && r.contains("-f matroska -y /v/a.mkv"), "{r}");
    let f = pipeline::recorder_args(Path::new("/v/a.mp4"), RecordFormat::FragmentedMp4).unwrap().join(" ");
    assert!(f.contains("-movflags +frag_keyframe+empty_moov+default_base_moof -f mp4"));
    let l = pipeline::relay_args("rtmps://h:443/app/key").unwrap();
    let j = l.join(" ");
    assert!(j.contains("-c copy -f flv") && j.contains("-protocol_whitelist tcp,tls,rtmp,rtmps") && l.last().unwrap() == "rtmps://h:443/app/key");
    assert!(pipeline::relay_args("udp://h:1234").is_err() && pipeline::relay_args("file:/x").is_err());
    let m = pipeline::remux_args(Path::new("a.mkv"), Path::new("a.partial.mp4")).unwrap().join(" ");
    assert!(m.contains("-c copy -movflags +faststart -f mp4 a.partial.mp4"));
    assert!(pipeline::remux_args(Path::new("concat:a|b"), Path::new("x.mp4")).is_err());
    assert!(pipeline::remux_args(Path::new("-i"), Path::new("x.mp4")).is_err());
    assert!(!pipeline::looks_like_url("C:\\Videos\\a.mkv") && pipeline::looks_like_url("tcp://x") && pipeline::looks_like_url("concat:x"));
}

// ---------- pre-flight ----------

fn ff() -> ffmpeg::Ffmpeg {
    ffmpeg::Ffmpeg { path: "/usr/bin/ffmpeg".into(), version: "9.1".into(), licence: BuildLicence::Lgpl }
}

fn probe_with(working: &[&str]) -> encoders::ProbeReport {
    let results = encoders::KNOWN.iter().map(|e| encoders::ProbeResult { id: e.id.into(), label: e.label.into(), listed: true, works: working.contains(&e.id), detail: String::new() }).collect();
    encoders::ProbeReport { results, best: encoders::pick_best(working) }
}

#[test]
fn preflight_reports_in_plain_words() {
    let dir = tempfile::tempdir().unwrap();
    let probe = probe_with(&["h264_nvenc", "libsvtav1"]);
    let video = VideoSource::TestPattern;
    let base = |stream: Option<preflight::StreamInput<'static>>| preflight::Input {
        ffmpeg: None,
        probe: None,
        encoder: "auto",
        video: &video,
        pip: None,
        sources: None,
        webcams: None,
        output_dir: dir.path(),
        video_kbps: 6000,
        audio_kbps: 160,
        stream,
    };
    let none = preflight::run(&base(None));
    assert!(!none.ok && none.items[0].level == Level::Fail, "missing FFmpeg fails");
    let f = ff();
    let mut i = base(Some(preflight::StreamInput { platform: "twitch", server: "rtmp://live.twitch.tv/app", key_present: true }));
    i.ffmpeg = Some(&f);
    i.probe = Some(&probe);
    let ok = preflight::run(&i);
    assert!(ok.ok, "{:?}", ok.items);
    assert_eq!(ok.encoder.as_deref(), Some("h264_nvenc"));
    i.encoder = "libsvtav1";
    let av1 = preflight::run(&i);
    assert!(!av1.ok && av1.items.iter().any(|x| x.name == "Stream codec" && x.level == Level::Fail), "Twitch needs H.264");
    i.encoder = "h264_nvenc";
    i.stream = Some(preflight::StreamInput { platform: "twitch", server: "http://nope", key_present: false });
    let bad = preflight::run(&i);
    assert!(bad.items.iter().any(|x| x.name == "Stream server" && x.level == Level::Fail));
    assert!(bad.items.iter().any(|x| x.name == "Stream key" && x.level == Level::Fail));
    i.stream = Some(preflight::StreamInput { platform: "twitch", server: "rtmp://live.twitch.tv/app", key_present: true });
    i.video_kbps = 9000;
    assert!(preflight::run(&i).items.iter().any(|x| x.name == "Bitrate" && x.level == Level::Warn));
    let file = dir.path().join("not-a-folder");
    std::fs::write(&file, b"x").unwrap();
    i.output_dir = &file;
    assert!(preflight::run(&i).items.iter().any(|x| x.name == "Output folder" && x.level == Level::Fail));
    assert!(preflight::resolve_encoder("libx264", Some(&probe)).is_err());
    assert!(preflight::resolve_encoder("h264_amf", Some(&probe)).is_err());
    assert_eq!(preflight::resolve_encoder("auto", Some(&probe_with(&[]))).is_err(), true);
    let pip = Pip { enabled: true, source: PipSource::Image { path: dir.path().join("missing.png").display().to_string() }, corner: Corner::TopLeft, scale_pct: 20, opacity_pct: 100, margin_px: 0 };
    let mut j = base(None);
    j.ffmpeg = Some(&f);
    j.probe = Some(&probe);
    j.pip = Some(&pip);
    assert!(preflight::run(&j).items.iter().any(|x| x.name == "Overlay" && x.level == Level::Fail));
}

// ---------- audio ----------

#[test]
fn resampler_keeps_rate_and_continuity() {
    for (from, to) in [(44100u32, 48000u32), (96000, 48000), (48000, 48000), (16000, 48000)] {
        let mut rs = Resampler::new(from, to);
        let mut out = Vec::new();
        let chunk = from as usize / 100;
        let mut phase = 0usize;
        for _ in 0..100 {
            let mut c = Vec::with_capacity(chunk * 2);
            for i in 0..chunk {
                let v = (2.0 * std::f32::consts::PI * 440.0 * (phase + i) as f32 / from as f32).sin() * 0.5;
                c.push(v);
                c.push(v);
            }
            phase += chunk;
            rs.process(&c, &mut out);
        }
        let frames = out.len() / 2;
        assert!((frames as i64 - to as i64).abs() <= (to / from) as i64 + 2, "{from}->{to}: {frames} (one input frame of delay is expected)");
        // No clicks at chunk joins: neighbouring samples of a 440 Hz tone differ only a little.
        let max_step = out.chunks(2).collect::<Vec<_>>().windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
        assert!(max_step < 0.05, "{from}->{to} step {max_step}");
    }
}

#[test]
fn mixer_gain_mute_meters_and_underruns() {
    let mut m = MixerCore::default();
    m.mic.active = true;
    m.set(ChannelId::Mic, ChannelSettings { gain_db: 6.0, ..Default::default() });
    m.mic.push(&audio::tone(1000.0, 0.25, 480, 48000));
    let out = m.mix(480);
    assert_eq!(out.len(), 960);
    assert!((m.mic.level.peak_db - (-6.02)).abs() < 0.2, "{}", m.mic.level.peak_db);
    assert!(m.master.peak_db > -7.0);
    let _ = m.mix(480);
    assert_eq!(m.underruns, 1, "an active device that sent nothing counts as an underrun");
    m.set(ChannelId::Mic, ChannelSettings { muted: true, ..Default::default() });
    m.mic.push(&audio::tone(1000.0, 0.9, 480, 48000));
    assert!(m.mix(480).iter().all(|s| *s == 0.0));
    m.set(ChannelId::Desktop, ChannelSettings { gain_db: 20.0, ..Default::default() });
    m.desktop.push(&audio::tone(100.0, 0.9, 480, 48000));
    assert!(m.mix(480).iter().all(|s| s.abs() <= 1.0), "the mix is clipped to full scale, never wraps");
    // Drift guard: a device that runs fast cannot pile up more than 0.25 s.
    m.desktop.push(&vec![0.1; 48000 * 2]);
    assert!(m.desktop.ring.len() <= 12000 * 2);
    let mut st = Vec::new();
    audio::to_stereo(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6], 3, &mut st);
    assert_eq!(st, vec![0.1, 0.2, 0.4, 0.5]);
    st.clear();
    audio::to_stereo(&[0.7], 1, &mut st);
    assert_eq!(st, vec![0.7, 0.7]);
    assert_eq!(audio::f32_to_le_bytes(&[1.0]), 1.0f32.to_le_bytes().to_vec());
    assert!((audio::gain_to_db(audio::db_to_gain(-12.0)) + 12.0).abs() < 1e-4);
}

#[test]
fn noise_suppression_lowers_steady_noise() {
    let mut m = MixerCore::default();
    m.set(ChannelId::Mic, ChannelSettings { noise_suppression: true, ..Default::default() });
    let mut seed = 12345u32;
    let mut noise = Vec::new();
    for _ in 0..48000 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let v = ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.1;
        noise.push(v);
        noise.push(v);
    }
    let before = audio::measure(&noise).rms_db;
    let mut levels = Vec::new();
    for c in noise.chunks(960) {
        m.mic.push(c);
        m.mix(480);
        levels.push(m.mic.level.rms_db);
    }
    let after = levels[20..].iter().sum::<f32>() / (levels.len() - 20) as f32;
    assert!(after < before - 3.0, "noise {before:.1} dB -> {after:.1} dB");
}

#[test]
fn audio_engine_taps_real_time_pcm_without_devices() {
    let e = audio::AudioEngine::new();
    let rx = e.tap();
    e.inject(ChannelId::Mic, &audio::tone(440.0, 0.5, 4800, 48000));
    let start = std::time::Instant::now();
    let mut bytes = 0usize;
    while start.elapsed() < std::time::Duration::from_millis(500) {
        if let Ok(b) = rx.recv_timeout(std::time::Duration::from_millis(50)) {
            bytes += b.len();
        }
    }
    let secs = bytes as f64 / (48000.0 * 8.0);
    assert!((0.35..0.65).contains(&secs), "tapped {secs:.3} s of audio in 0.5 s");
    assert!(e.meters().master.peak_db > -120.0 || secs > 0.0);
}

// ---------- util ----------

#[test]
fn utility_helpers() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("sub").join("a.json");
    util::atomic_write(&p, b"one").unwrap();
    util::atomic_write(&p, b"two").unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"two");
    assert_eq!(std::fs::read_dir(p.parent().unwrap()).unwrap().count(), 1, "no temp files left behind");
    std::fs::write(dir.path().join("x.mkv"), b"").unwrap();
    assert_eq!(util::unique_path(dir.path(), "x", "mkv"), dir.path().join("x (2).mkv"));
    assert_eq!(util::unique_path(dir.path(), "y", "mkv"), dir.path().join("y.mkv"));
    let stem = util::timestamp_stem("TekStream");
    assert!(stem.starts_with("TekStream 20") && !stem.contains([':', '/', '\\', '*', '?', '"', '<', '>', '|']));
    assert_eq!(util::human_bytes(1536), "1.5 KB");
    assert_eq!(util::clock(3723.0), "1:02:03");
    assert_eq!(util::clock(62.0), "01:02");
    assert!(util::free_space(dir.path()).unwrap() > 0);
    assert!(util::free_space(&dir.path().join("not/yet/made")).unwrap() > 0);
    util::check_writable(&dir.path().join("new")).unwrap();
    assert_eq!(util::partial_beside(Path::new("/v/clip.mp4")).extension().unwrap(), "mp4");
}

#[test]
fn self_check_text_reports_ten_points() {
    let r = tekstream_core::diagnose::Report {
        facts: vec![("Version".into(), "x".into())],
        checks: (0..10).map(|i| tekstream_core::diagnose::run_check(&format!("c{i}"), || Ok("fine".into()))).collect(),
        ok: true,
    };
    assert!(r.to_text().ends_with("RESULT: PASS (10/10 checks passed)"));
    let crash = tekstream_core::diagnose::run_check("boom", || panic!("x"));
    assert!(!crash.ok && crash.detail == "crashed");
}

// ---------- process trees (Chocolatey/Scoop/Winget ffmpeg shims) ----------

/// A wrapper that starts a long-lived grandchild which inherits our stdout, like the ffmpeg.exe shim.
fn shim_command() -> std::process::Command {
    #[cfg(unix)]
    {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "sleep 60 & wait"]);
        c
    }
    #[cfg(windows)]
    {
        let mut c = std::process::Command::new("cmd");
        c.args(["/c", "ping -n 60 127.0.0.1"]);
        c
    }
}

#[test]
fn killing_a_shim_also_kills_the_real_process_and_closes_its_pipes() {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    use tekstream_core::proc_tree::ManagedChild;

    let mut child = ManagedChild::spawn(shim_command().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())).unwrap();
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let t_out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
    });
    let t_err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
    });
    std::thread::sleep(Duration::from_millis(400)); // let the wrapper start its grandchild
    assert!(child.try_wait().unwrap().is_none(), "the wrapper is still running");
    let start = Instant::now();
    child.kill().unwrap();
    child.wait().unwrap();
    t_out.join().unwrap();
    t_err.join().unwrap();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(3), "stop took {took:?}: the grandchild kept the pipes open");
    child.kill().unwrap_or(()); // killing twice is harmless
}

#[test]
fn managed_child_is_a_normal_child_when_nothing_goes_wrong() {
    use std::io::Read;
    use std::process::Stdio;
    use tekstream_core::proc_tree::ManagedChild;
    #[cfg(unix)]
    let mut cmd = {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "echo hello; exit 3"]);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/c", "echo hello & exit 3"]);
        c
    };
    let mut child = ManagedChild::spawn(cmd.stdout(Stdio::piped())).unwrap();
    let mut s = String::new();
    child.stdout.take().unwrap().read_to_string(&mut s).unwrap();
    assert!(s.contains("hello"));
    assert_eq!(child.wait().unwrap().code(), Some(3));
    assert!(child.id() > 0);
}
