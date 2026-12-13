//! The command line as a user runs it: real process, real exit codes, real files.
use std::path::Path;
use std::process::{Command, Output};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tekstream-cli")).args(args).env_remove("TEKSTREAM_STREAM_KEY").output().unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn have_ffmpeg() -> bool {
    tekstream_core::ffmpeg::discover(None).is_some()
}

#[test]
fn version_and_help() {
    let v = cli(&["--version"]);
    assert!(v.status.success());
    assert_eq!(String::from_utf8_lossy(&v.stdout).trim(), format!("tekstream-cli {}", tekstream_core::VERSION));
    let h = cli(&["--help"]);
    assert!(h.status.success());
    for cmd in ["diagnose", "probe", "sources", "preflight", "record", "remux"] {
        assert!(text(&h).contains(cmd), "help lists {cmd}");
    }
}

#[test]
fn unknown_commands_and_options_fail_politely() {
    let o = cli(&["fly"]);
    assert!(!o.status.success());
    assert!(!text(&o).contains("panicked"), "{}", text(&o));
    let o = cli(&["record", "--seconds", "1", "--bogus"]);
    assert!(!o.status.success());
    assert!(!text(&o).contains("panicked"));
}

#[test]
fn diagnose_passes_and_exits_zero() {
    let o = cli(&["diagnose"]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("RESULT: PASS (10/10 checks passed)"), "{t}");
}

#[test]
fn record_a_short_test_pattern_then_remux_it_again() {
    if !have_ffmpeg() {
        eprintln!("skipped: no FFmpeg");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().to_str().unwrap();
    let o = cli(&["record", "--seconds", "3", "--source", "test", "--size", "320x180", "--fps", "30", "--kbps", "600", "--audio", "tone", "--keep-original", "--out", out]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("PRE-FLIGHT: READY"), "{t}");
    let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().path()).collect();
    let mkv = files.iter().find(|p| p.extension().is_some_and(|e| e == "mkv")).expect("kept MKV").clone();
    let mp4 = files.iter().find(|p| p.extension().is_some_and(|e| e == "mp4")).expect("remuxed MP4").clone();
    assert!(std::fs::metadata(&mp4).unwrap().len() > 1000);
    assert!(mkv.file_name().unwrap().to_string_lossy().starts_with("TekStream "), "timestamped name");

    // Remux the kept MKV by hand into a new file.
    let again = dir.path().join("again.mp4");
    let o = cli(&["remux", mkv.to_str().unwrap(), again.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(std::fs::metadata(&again).unwrap().len() > 1000);

    // Never overwrite an existing file.
    let before = std::fs::read(&again).unwrap();
    let o = cli(&["remux", mkv.to_str().unwrap(), again.to_str().unwrap()]);
    assert!(!o.status.success(), "remux must refuse to overwrite: {}", text(&o));
    assert_eq!(std::fs::read(&again).unwrap(), before);
}

#[test]
fn remux_reports_missing_and_broken_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let o = cli(&["remux"]);
    assert!(!o.status.success());
    let missing = dir.path().join("nope.mkv");
    let o = cli(&["remux", missing.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(!text(&o).contains("panicked"));
    if have_ffmpeg() {
        let junk = dir.path().join("junk.mkv");
        std::fs::write(&junk, b"this is not a video").unwrap();
        let out = dir.path().join("junk.mp4");
        let o = cli(&["remux", junk.to_str().unwrap(), out.to_str().unwrap()]);
        assert!(!o.status.success(), "{}", text(&o));
        assert!(!Path::new(&out).exists(), "no half-written MP4 is left behind");
    }
}
