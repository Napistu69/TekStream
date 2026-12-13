//! Bridge tests: every command path the window uses, without a window or a sound card.
use super::*;
use serde_json::json;
use tekstream_core::credentials::MemoryStore;
use tekstream_core::linked_names::FORBIDDEN_CRATES;
use tekstream_core::sources::VideoSource;

fn state(dir: &Path) -> AppState {
    AppState::new(dir.to_path_buf(), Box::new(MemoryStore::default()), false)
}

fn have_ffmpeg() -> bool {
    tekstream_core::ffmpeg::discover(None).is_some()
}

/// A small, fast profile so tests don't encode 1080p60.
fn small(st: &AppState, dir: &Path) {
    let mut p = st.get_profile();
    p.output.width = 320;
    p.output.height = 180;
    p.output.fps = 30;
    p.output.video_kbps = 600;
    p.recording.folder = dir.join("rec").display().to_string();
    p.audio.mic_device = String::new();
    p.audio.desktop_device = String::new();
    st.save_profile(p).unwrap();
}

#[test]
fn diagnose_passes_with_the_real_config() {
    let r = diagnose();
    println!("{}", r.to_text());
    assert!(r.ok, "{}", r.to_text());
    assert_eq!(r.checks.len(), 10);
    assert!(LINKED_CRATES.lines().count() > 50, "linked crate list is empty");
    assert!(LINKED_CRATES.lines().any(|l| l == "tauri"));
    assert!(LINKED_CRATES.lines().any(|l| l == "global-hotkey"));
    for bad in FORBIDDEN_CRATES.iter().copied() {
        assert!(!LINKED_CRATES.lines().any(|l| l == bad), "{bad} is linked into the app");
    }
}

#[test]
fn config_is_offline_and_frameless() {
    check_window_config(TAURI_CONF, CAPABILITIES).unwrap();
    let v: serde_json::Value = serde_json::from_str(TAURI_CONF).unwrap();
    assert_eq!(v["mainBinaryName"], json!("TekStream"));
    assert_eq!(v["bundle"]["targets"], json!(["nsis"]));
    let bad_caps = CAPABILITIES.replace("\"dialog:allow-open\"", "\"opener:default\"");
    assert!(check_window_config(TAURI_CONF, &bad_caps).is_err());
    let bad_conf = TAURI_CONF.replace("\"decorations\": false", "\"decorations\": true");
    assert!(check_window_config(&bad_conf, CAPABILITIES).is_err());
    let net_conf = TAURI_CONF.replace("connect-src ipc:", "connect-src https://example.com ipc:");
    assert!(check_window_config(&net_conf, CAPABILITIES).is_err());
}

#[test]
fn only_our_own_links_open() {
    assert!(check_link("https://github.com/Napistu69/TekStream").is_ok());
    assert!(check_link("https://overseer.ae").is_ok());
    for bad in ["https://evil.example", "http://overseer.ae", "file:///C:/Windows/system32/calc.exe", "https://github.com/Napistu69/TekStream/../../x", ""] {
        assert!(check_link(bad).is_err(), "{bad}");
    }
}

#[test]
fn app_info_lists_themes_presets_and_links() {
    let d = tempfile::tempdir().unwrap();
    let i = state(d.path()).app_info();
    assert_eq!(i.themes.iter().map(|t| t.label).collect::<Vec<_>>(), ["Ember", "Jungle"]);
    assert_eq!(i.platforms.len(), 7);
    assert_eq!(i.github, "https://github.com/Napistu69/TekStream");
    assert_eq!(i.overseer, "https://overseer.ae");
    assert_eq!(i.replay_lengths, vec![15, 30, 60, 120]);
}

#[test]
fn settings_default_offline_and_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let st = state(d.path());
    let s = st.get_settings();
    assert_eq!(s.theme, "ember");
    assert!(!s.update_check, "update check must be off by default");
    let mut s2 = s.clone();
    s2.theme = "Jungle".into();
    s2.font_size = 99;
    s2.custom.accent = Some("#00FF7F".into());
    s2.hotkeys.record = "F9".into(); // no modifier: falls back to the default
    let saved = st.save_settings(s2).unwrap();
    assert_eq!(saved.theme, "jungle");
    assert_eq!(saved.font_size, 24);
    assert_eq!(saved.custom.accent.as_deref(), Some("#00ff7f"));
    assert_eq!(saved.hotkeys.record, "Ctrl+Shift+F9");
    let again = state(d.path());
    assert_eq!(again.get_settings(), saved, "settings persist across restarts");
}

#[test]
fn default_hotkeys_parse_and_bad_ones_are_refused() {
    for (_, keys) in hotkeys::plan(&Settings::default().hotkeys) {
        hotkeys::parse(keys).unwrap_or_else(|e| panic!("{e}"));
    }
    assert!(hotkeys::parse("Win+Alt+R").is_ok());
    assert!(hotkeys::parse("Ctrl+Nope").is_err());
}

#[test]
fn stream_key_lives_in_the_key_store_never_in_files() {
    let d = tempfile::tempdir().unwrap();
    let st = state(d.path());
    assert!(!st.has_stream_key().unwrap());
    assert!(st.set_stream_key("   ").is_err(), "empty keys are refused");
    let key = "live_123456789_AbCdEfGhIjKlMnOp";
    st.set_stream_key(key).unwrap();
    assert!(st.has_stream_key().unwrap());
    let mut p = st.get_profile();
    p.stream.server = "rtmp://live.twitch.tv/app".into();
    st.save_profile(p.clone()).unwrap();
    // A profile that would leak the key into a file is refused and nothing changes.
    p.stream.server = format!("rtmp://live.twitch.tv/app/{key}");
    assert!(st.save_profile(p).is_err());
    assert_eq!(st.get_profile().stream.server, "rtmp://live.twitch.tv/app");
    for f in std::fs::read_dir(d.path()).unwrap() {
        let f = f.unwrap().path();
        if f.is_file() {
            assert!(!std::fs::read_to_string(&f).unwrap_or_default().contains(key), "{} holds the key", f.display());
        }
    }
    st.delete_stream_key().unwrap();
    assert!(!st.has_stream_key().unwrap());
}

#[test]
fn scenes_and_profile_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let st = state(d.path());
    let mut sc = st.get_scenes();
    sc.scenes.push(tekstream_core::scene::Scene { name: "  ".into(), video: VideoSource::TestPattern, pip: None });
    sc.active = 9;
    let saved = st.save_scenes(sc).unwrap();
    assert_eq!(saved.scenes.len(), 2);
    assert_eq!(saved.scenes[1].name, "Scene");
    assert_eq!(saved.active, 0);
    let mut p = st.get_profile();
    p.output.encoder = "libx264".into();
    p.replay.seconds = 45;
    let p = st.save_profile(p).unwrap();
    assert_eq!(p.output.encoder, "auto", "GPL encoders are never kept");
    assert_eq!(p.replay.seconds, 30);
    let again = state(d.path());
    assert_eq!(again.get_scenes(), saved);
    assert_eq!(again.get_profile(), p);
}

#[test]
fn mixer_channels_and_mute_hotkey() {
    let d = tempfile::tempdir().unwrap();
    let st = state(d.path());
    let c = st.set_channel(ChannelId::Mic, ChannelSettings { gain_db: 99.0, muted: false, noise_suppression: true }).unwrap();
    assert_eq!(c.gain_db, 20.0);
    assert_eq!(st.meters().mic_settings, c);
    assert_eq!(st.act(Action::MuteMic).unwrap(), "Microphone muted.");
    assert!(st.meters().mic_settings.muted);
    assert!(st.get_profile().audio.mic.muted, "mute is remembered");
    assert_eq!(st.act(Action::MuteMic).unwrap(), "Microphone on.");
}

#[test]
fn friendly_errors_without_ffmpeg_or_key() {
    let d = tempfile::tempdir().unwrap();
    let st = state(d.path());
    let mut s = st.get_settings();
    s.ffmpeg_path = d.path().join("no-ffmpeg-here.exe").display().to_string();
    st.save_settings(s).unwrap();
    let e = st.record_start().unwrap_err();
    assert!(e.contains("FFmpeg was not found"), "{e}");
    assert!(st.status().is_none());
    assert!(!st.ffmpeg_status().found);
    let r = st.preflight(true).unwrap();
    assert!(!r.ok);
    assert_eq!(st.act(Action::SaveReplay).unwrap_err(), "Turn on the replay buffer first.");
    let e = st.stream_start().unwrap_err();
    assert!(e.contains("stream key"), "{e}");
}

#[test]
fn record_replay_and_preview_through_the_bridge() {
    if !have_ffmpeg() {
        eprintln!("skipped: no FFmpeg");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let st = state(d.path());
    small(&st, d.path());
    let f = st.start_studio().unwrap();
    assert!(f.found && f.encoder.is_some(), "{f:?}");
    let start = std::time::Instant::now();
    while st.preview_frame().is_empty() && start.elapsed().as_secs() < 15 {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(&st.preview_frame()[..2], &[0xFF, 0xD8], "a JPEG preview frame arrives");

    let pf = st.preflight(false).unwrap();
    assert!(pf.ok, "{pf:?}");
    st.replay_start().unwrap();
    let msg = st.act(Action::Record).unwrap();
    assert!(msg.starts_with("Recording to "), "{msg}");
    assert_eq!(st.status().unwrap().badges, vec!["REC", "REPLAY"]);
    // Busy: changing the source is refused and the old scene is kept.
    let mut sc = st.get_scenes();
    let before = sc.clone();
    sc.scenes[0].video = VideoSource::X11 { display: ":99".into() };
    assert!(st.save_scenes(sc).is_err());
    assert_eq!(st.get_scenes(), before);
    std::thread::sleep(std::time::Duration::from_secs(3));
    let clip = st.act(Action::SaveReplay).unwrap();
    assert!(clip.starts_with("Replay saved: "), "{clip}");
    let msg = st.act(Action::Record).unwrap();
    assert!(msg.starts_with("Recording saved: "), "{msg}");
    st.replay_stop().unwrap();
    st.shutdown();
    let files: Vec<_> = std::fs::read_dir(d.path().join("rec")).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(files.iter().any(|p| p.extension().is_some_and(|e| e == "mp4" || e == "mkv")), "{files:?}");
}
