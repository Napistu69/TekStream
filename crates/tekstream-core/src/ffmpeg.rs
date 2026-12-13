//! Finding and running FFmpeg (always a separate program, never linked into TekStream).
//!
//! Every FFmpeg call is an absolute program path plus an argument list (no shell, so nothing in a
//! file or window name can run as a command), runs with no console window on Windows, and gets
//! -nostdin unless TekStream feeds it data on stdin.
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BuildLicence {
    /// Built without --enable-gpl / --enable-nonfree: the kind TekStream recommends.
    Lgpl,
    /// --enable-gpl: works, but must never be bundled with TekStream.
    Gpl,
    /// --enable-nonfree: not redistributable at all.
    Nonfree,
    Unknown,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Ffmpeg {
    pub path: PathBuf,
    pub version: String,
    pub licence: BuildLicence,
}

pub fn exe_name() -> &'static str {
    if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" }
}

/// Where to look, in order: the Settings path, next to TekStream, an "ffmpeg" folder next to
/// TekStream, then every folder on PATH.
pub fn candidates(custom: Option<&str>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(c) = custom.map(str::trim).filter(|c| !c.is_empty()) {
        let p = PathBuf::from(c);
        v.push(if p.is_dir() { p.join(exe_name()) } else { p });
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            v.push(d.join(exe_name()));
            v.push(d.join("ffmpeg").join(exe_name()));
            v.push(d.join("ffmpeg").join("bin").join(exe_name()));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&path) {
            v.push(d.join(exe_name()));
        }
    }
    v
}

/// A Command for program with no console window on Windows and stdin closed.
pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.stdin(Stdio::null());
    c
}

pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }
}

/// Runs program with args, collecting output, killing it after timeout.
pub fn run(program: &Path, args: &[OsString], timeout: Duration) -> crate::Result<Output> {
    let mut child = command(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", program.display()))?;
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let t1 = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = so.read_to_end(&mut s);
        s
    });
    let t2 = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = se.read_to_end(&mut s);
        s
    });
    let start = Instant::now();
    let mut timed_out = false;
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                timed_out = true;
                break child.wait().ok().and_then(|s| s.code());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let stdout = String::from_utf8_lossy(&t1.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&t2.join().unwrap_or_default()).into_owned();
    Ok(Output { code, stdout, stderr, timed_out })
}

pub fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// "ffmpeg version 7.1.6-0+deb13u1 Copyright ..." -> "7.1.6-0+deb13u1".
pub fn parse_version(first_line: &str) -> Option<String> {
    let rest = first_line.trim().strip_prefix("ffmpeg version ")?;
    Some(rest.split_whitespace().next()?.to_string())
}

/// Reads the licence class from "ffmpeg -version" or "-buildconf" text.
pub fn parse_licence(text: &str) -> BuildLicence {
    if !text.contains("configuration:") && !text.contains("--") {
        return BuildLicence::Unknown;
    }
    if text.contains("--enable-nonfree") {
        BuildLicence::Nonfree
    } else if text.contains("--enable-gpl") {
        BuildLicence::Gpl
    } else {
        BuildLicence::Lgpl
    }
}

/// Checks one candidate: runs "-version" and reads its version and licence.
pub fn identify(path: &Path) -> Option<Ffmpeg> {
    if !path.is_file() {
        return None;
    }
    let out = run(path, &os(&["-hide_banner", "-version"]), Duration::from_secs(10)).ok()?;
    if !out.ok() {
        return None;
    }
    let version = parse_version(out.stdout.lines().next().unwrap_or(""))?;
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Some(Ffmpeg { path: strip_verbatim(path), version, licence: parse_licence(&out.stdout) })
}

/// Windows canonicalize gives "\\?\C:\..."; FFmpeg and people prefer "C:\...".
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p,
    }
}

/// The first working FFmpeg, in candidates() order.
pub fn discover(custom: Option<&str>) -> Option<Ffmpeg> {
    candidates(custom).iter().find_map(|p| identify(p))
}

/// ffprobe beside ffmpeg (same folder), if present.
pub fn ffprobe_beside(ff: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };
    let p = ff.with_file_name(name);
    p.is_file().then_some(p)
}

/// Parses "ffmpeg -encoders": lines like " V....D h264_nvenc   NVIDIA NVENC H.264 encoder".
pub fn parse_encoder_list(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut started = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("------") {
            started = true;
            continue;
        }
        if !started {
            continue;
        }
        let mut parts = t.split_whitespace();
        let (Some(flags), Some(name)) = (parts.next(), parts.next()) else { continue };
        if flags.len() == 6 && flags.chars().all(|c| c == '.' || c.is_ascii_uppercase()) {
            out.push(name.to_string());
        }
    }
    out
}

pub fn list_encoders(ff: &Ffmpeg) -> crate::Result<Vec<String>> {
    let out = run(&ff.path, &os(&["-hide_banner", "-encoders"]), Duration::from_secs(15))?;
    if !out.ok() {
        return Err(format!("ffmpeg -encoders failed: {}", out.stderr.trim()));
    }
    Ok(parse_encoder_list(&out.stdout))
}

/// Parses "ffmpeg -filters" for filter names (used to confirm overlay, amix and friends).
pub fn parse_filter_list(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            let flags = p.next()?;
            let name = p.next()?;
            (flags.len() == 3 && flags.chars().all(|c| matches!(c, 'T' | 'S' | 'C' | '.'))).then(|| name.to_string())
        })
        .collect()
}

/// Seconds of media in a file, through ffprobe when present, else by FFmpeg's own decode report.
pub fn media_duration(ff: &Path, file: &Path) -> crate::Result<f64> {
    if let Some(probe) = ffprobe_beside(ff) {
        let args = vec![
            OsString::from("-v"), "error".into(), "-show_entries".into(), "format=duration".into(), "-of".into(),
            "default=noprint_wrappers=1:nokey=1".into(), file.as_os_str().to_owned(),
        ];
        let out = run(&probe, &args, Duration::from_secs(30))?;
        if out.ok() {
            if let Ok(d) = out.stdout.trim().parse::<f64>() {
                return Ok(d);
            }
        }
    }
    let args = vec![OsString::from("-hide_banner"), "-nostdin".into(), "-i".into(), file.as_os_str().to_owned(), "-f".into(), "null".into(), "-".into()];
    let out = run(ff, &args, Duration::from_secs(120))?;
    // The last "time=00:00:05.03" in the progress lines.
    let t = out.stderr.rsplit("time=").next().and_then(|s| s.split_whitespace().next()).ok_or("no duration found")?;
    parse_clock(t).ok_or_else(|| format!("could not read the length of {}", file.display()))
}

/// "00:01:02.50" -> 62.5
pub fn parse_clock(t: &str) -> Option<f64> {
    let parts: Vec<&str> = t.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    Some(parts[0].parse::<f64>().ok()? * 3600.0 + parts[1].parse::<f64>().ok()? * 60.0 + parts[2].parse::<f64>().ok()?)
}
