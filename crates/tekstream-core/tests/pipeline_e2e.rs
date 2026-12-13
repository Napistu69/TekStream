//! End-to-end tests with a real FFmpeg: recording, remux, overlay, crash safety, replay buffer,
//! RTMP streaming with a dropped connection, and the live preview. Each test prints "skipped"
//! and passes when FFmpeg (or a usable encoder) is missing, so CI without FFmpeg stays green.
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tekstream_core::audio::{self, AudioEngine, ChannelId};
use tekstream_core::encoders;
use tekstream_core::ffmpeg::{self, Ffmpeg};
use tekstream_core::pipeline::{AudioInput, EncoderPlan, PreviewOut};
use tekstream_core::scene::{Corner, Pip, PipSource, RecordFormat};
use tekstream_core::sources::VideoSource;
use tekstream_core::studio::{StreamState, Studio, StudioPlan};

struct Env {
    ff: Ffmpeg,
    encoder: String,
}

fn env() -> Option<&'static Env> {
    static E: OnceLock<Option<Env>> = OnceLock::new();
    E.get_or_init(|| {
        let ff = ffmpeg::discover(None)?;
        let p = encoders::probe(&ff).ok()?;
        let encoder = p.best?;
        Some(Env { ff, encoder })
    })
    .as_ref()
}

macro_rules! need_ffmpeg {
    () => {
        match env() {
            Some(e) => e,
            None => {
                eprintln!("skipped: FFmpeg or a usable LGPL encoder is not available here");
                return;
            }
        }
    };
}

fn plan(e: &Env, dir: &Path) -> StudioPlan {
    StudioPlan {
        encoder: EncoderPlan { video: VideoSource::TestPattern, pip: None, audio: AudioInput::MixerPipe, width: 320, height: 180, fps: 30, video_kbps: 800, audio_kbps: 96, keyframe_sec: 1, encoder: e.encoder.clone(), preview: None },
        record_format: RecordFormat::Mkv,
        record_dir: dir.to_path_buf(),
        remux_to_mp4: true,
        keep_original: false,
        replay_seconds: 15,
        replay_container: "mp4".into(),
    }
}

fn probe_streams(e: &Env, file: &Path) -> String {
    let probe = ffmpeg::ffprobe_beside(&e.ff.path).expect("ffprobe next to ffmpeg");
    let out = Command::new(probe).args(["-v", "error", "-show_entries", "stream=codec_type,width,height", "-of", "csv=p=0"]).arg(file).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}");
}

fn engine_with_tone() -> Arc<Mutex<AudioEngine>> {
    let e = AudioEngine::new();
    e.inject(ChannelId::Mic, &audio::tone(440.0, 0.3, 12000, 48000));
    Arc::new(Mutex::new(e))
}

#[test]
fn probe_finds_a_working_encoder_and_never_a_gpl_one() {
    let e = need_ffmpeg!();
    let r = encoders::probe(&e.ff).unwrap();
    assert_eq!(r.results.len(), encoders::KNOWN.len());
    assert!(r.working().iter().all(|id| !encoders::NEVER.contains(id)));
    assert!(r.best.is_some());
}

#[test]
fn records_mkv_with_overlay_and_sound_then_remuxes_to_mp4() {
    let e = need_ffmpeg!();
    let dir = tempfile::tempdir().unwrap();
    let logo = dir.path().join("logo.png");
    let st = Command::new(&e.ff.path).args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=c=red:s=64x64", "-frames:v", "1"]).arg(&logo).status().unwrap();
    assert!(st.success());
    let mut p = plan(e, dir.path());
    p.encoder.pip = Some(Pip { enabled: true, source: PipSource::Image { path: logo.display().to_string() }, corner: Corner::BottomRight, scale_pct: 20, opacity_pct: 80, margin_px: 8 });
    let studio = Studio::new(e.ff.path.clone(), Some(engine_with_tone()));
    studio.set_plan(p).unwrap();
    let mkv = studio.start_recording().unwrap();
    assert_eq!(mkv.extension().unwrap(), "mkv");
    assert_eq!(studio.status().badges, vec!["REC"]);
    std::thread::sleep(Duration::from_secs(4));
    let s = studio.status();
    assert!(s.recording.as_ref().unwrap().bytes > 0, "the MKV grows while recording (crash-safe)");
    assert!(s.progress.frame > 0, "progress lines are parsed: {:?}", s.progress);
    let mp4 = studio.stop_recording().unwrap();
    wait_for("the MP4 remux", 30, || mp4.is_file());
    wait_for("the MKV to be removed after the remux", 10, || !mkv.exists());
    let d = ffmpeg::media_duration(&e.ff.path, &mp4).unwrap();
    assert!(d > 1.5, "recorded {d:.2} s");
    let streams = probe_streams(e, &mp4);
    assert!(streams.contains("video,320,180") && streams.contains("audio"), "{streams}");
    assert_eq!(studio.status().badges, vec!["IDLE"]);
    assert!(!studio.status().encoder_running, "the encoder stops with the last output");
}

#[test]
fn fragmented_mp4_and_mkv_survive_a_cut_off_file() {
    let e = need_ffmpeg!();
    let dir = tempfile::tempdir().unwrap();
    for format in [RecordFormat::FragmentedMp4, RecordFormat::Mkv] {
        let mut p = plan(e, dir.path());
        p.record_format = format;
        p.remux_to_mp4 = false;
        let studio = Studio::new(e.ff.path.clone(), None);
        studio.set_plan(p).unwrap();
        let f = studio.start_recording().unwrap();
        std::thread::sleep(Duration::from_secs(4));
        let len = std::fs::metadata(&f).unwrap().len();
        // Simulate a power cut: copy what is on disk right now, cut off mid-write.
        let cut = dir.path().join(format!("cut.{}", f.extension().unwrap().to_string_lossy()));
        let bytes = std::fs::read(&f).unwrap();
        std::fs::write(&cut, &bytes[..(bytes.len() * 7 / 10)]).unwrap();
        studio.stop_recording().unwrap();
        assert!(len > 0);
        let d = ffmpeg::media_duration(&e.ff.path, &cut).unwrap();
        assert!(d > 0.3, "{format:?}: a cut-off file still plays ({d:.2} s)");
    }
}

#[test]
fn replay_buffer_saves_the_last_seconds() {
    let e = need_ffmpeg!();
    let dir = tempfile::tempdir().unwrap();
    let studio = Studio::new(e.ff.path.clone(), Some(engine_with_tone()));
    studio.set_plan(plan(e, dir.path())).unwrap();
    assert!(studio.save_replay().is_err(), "refused while off");
    studio.start_replay().unwrap();
    assert_eq!(studio.status().badges, vec!["REPLAY"]);
    std::thread::sleep(Duration::from_secs(5));
    let clip = studio.save_replay().unwrap();
    let clip2 = studio.save_replay().unwrap();
    assert_ne!(clip, clip2, "a second save never overwrites the first");
    let d = ffmpeg::media_duration(&e.ff.path, &clip).unwrap();
    assert!(d > 1.5 && d < 6.0, "replay {d:.2} s");
    assert!(probe_streams(e, &clip).contains("audio"));
    let r = studio.status().replay.unwrap();
    assert!(r.held_s > 1.0 && r.bytes > 0);
    studio.stop_replay();
    assert!(!studio.status().encoder_running);
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn rtmp_server(ff: &Path, port: u16, out: &Path) -> Child {
    Command::new(ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-listen", "1", "-f", "flv", "-i"])
        .arg(format!("rtmp://127.0.0.1:{port}/live/test"))
        .args(["-c", "copy", "-f", "flv"])
        .arg(out)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn rtmp_stream_reconnects_without_interrupting_the_recording() {
    let e = need_ffmpeg!();
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let key = "test_key_9f8e7d6c5b4a";
    let out1 = dir.path().join("server1.flv");
    let out2 = dir.path().join("server2.flv");
    let mut server = rtmp_server(&e.ff.path, port, &out1);
    std::thread::sleep(Duration::from_millis(500));
    let mut p = plan(e, dir.path());
    p.keep_original = true;
    let studio = Studio::new(e.ff.path.clone(), Some(engine_with_tone()));
    studio.set_plan(p).unwrap();
    let started = Instant::now();
    let mkv = studio.start_recording().unwrap();
    let url = tekstream_core::stream::full_url(&format!("rtmp://127.0.0.1:{port}/live"), key).unwrap();
    studio.start_stream(&url, key).unwrap();
    wait_for("the stream to go live", 20, || matches!(studio.status().stream, StreamState::Live { .. }));
    assert_eq!(studio.status().badges, vec!["REC", "LIVE"]);
    std::thread::sleep(Duration::from_secs(2));
    // The network drops: the server goes away.
    let _ = server.kill();
    let _ = server.wait();
    wait_for("the stream to notice and back off", 30, || matches!(studio.status().stream, StreamState::Reconnecting { .. }));
    assert!(studio.status().recording.is_some(), "the recording keeps going while the stream is down");
    let mut server2 = rtmp_server(&e.ff.path, port, &out2);
    wait_for("the stream to come back", 40, || matches!(studio.status().stream, StreamState::Live { .. }));
    std::thread::sleep(Duration::from_secs(2));
    let s = studio.status();
    assert!(s.stream_reconnects >= 1);
    studio.stop_stream();
    let _ = server2.wait_timeout_or_kill(Duration::from_secs(10));
    let total = started.elapsed().as_secs_f64();
    let mp4 = studio.stop_recording().unwrap();
    wait_for("the recording remux", 30, || mp4.is_file());
    let rec = ffmpeg::media_duration(&e.ff.path, &mp4).unwrap();
    assert!(rec > total - 4.0, "the recording is continuous: {rec:.1} s of {total:.1} s");
    assert!(mkv.is_file(), "keep_original kept the MKV");
    let d1 = ffmpeg::media_duration(&e.ff.path, &out1).unwrap_or(0.0);
    let d2 = ffmpeg::media_duration(&e.ff.path, &out2).unwrap();
    assert!(d2 > 0.5, "the second connection carried video ({d1:.1} s then {d2:.1} s)");
    let log: Vec<String> = studio.status().log.iter().map(|l| l.text.clone()).collect();
    assert!(log.iter().any(|l| l.contains("Stream dropped")), "{log:?}");
    assert!(log.iter().all(|l| !l.contains(key)), "the stream key leaked into the log: {log:?}");
}

trait WaitKill {
    fn wait_timeout_or_kill(&mut self, d: Duration) -> Option<std::process::ExitStatus>;
}
impl WaitKill for Child {
    fn wait_timeout_or_kill(&mut self, d: Duration) -> Option<std::process::ExitStatus> {
        let end = Instant::now() + d;
        while Instant::now() < end {
            if let Ok(Some(s)) = self.try_wait() {
                return Some(s);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.kill();
        self.wait().ok()
    }
}

#[test]
fn live_preview_frames_arrive_when_idle_and_while_recording() {
    let e = need_ffmpeg!();
    let dir = tempfile::tempdir().unwrap();
    let pv: PathBuf = dir.path().join("preview.jpg");
    let studio = Studio::new(e.ff.path.clone(), None);
    studio.set_preview(Some(PreviewOut { path: pv.clone(), width: 320, fps: 5 }));
    studio.set_plan(plan(e, dir.path())).unwrap();
    wait_for("an idle preview frame", 15, || studio.preview_jpeg().is_some());
    assert!(studio.status().preview_running);
    let first = studio.preview_jpeg().unwrap();
    assert_eq!(&first[..2], &[0xFF, 0xD8]);
    studio.start_recording().unwrap();
    wait_for("a preview frame from the encoder", 15, || studio.preview_jpeg().is_some_and(|b| b != first));
    studio.stop_recording();
    let log: Vec<String> = studio.status().log.iter().map(|l| l.text.clone()).collect();
    assert!(log.iter().all(|l| !l.contains("Error opening output")), "{log:?}");
    studio.set_preview(None);
    assert!(studio.preview_jpeg().is_none());
}

#[test]
fn source_changes_are_refused_while_live_outputs_run() {
    let e = need_ffmpeg!();
    let dir = tempfile::tempdir().unwrap();
    let studio = Studio::new(e.ff.path.clone(), None);
    let p = plan(e, dir.path());
    studio.set_plan(p.clone()).unwrap();
    studio.start_replay().unwrap();
    let mut other = p.clone();
    other.encoder.width = 640;
    other.encoder.height = 360;
    assert!(studio.set_plan(other.clone()).is_err());
    assert!(studio.set_plan(p).is_ok(), "the same plan is fine");
    studio.stop_replay();
    assert!(studio.set_plan(other).is_ok());
}
