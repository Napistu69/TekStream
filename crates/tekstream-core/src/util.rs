//! Small helpers: atomic file writes, timestamped names, free disk space, writability.
use std::path::{Path, PathBuf};

/// Write to "<name>.tmp-<pid>" beside the target, flush, then rename over the target.
/// A crash mid-write never leaves a half-written file under the real name.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> crate::Result<()> {
    use std::io::Write;
    if let Some(d) = path.parent() {
        if !d.as_os_str().is_empty() {
            std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
        }
    }
    let tmp = temp_beside(path, "tmp");
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("Cannot write {}: {e}", tmp.display()))?;
        f.write_all(bytes).map_err(|e| format!("Cannot write {}: {e}", tmp.display()))?;
        f.sync_all().ok();
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Cannot save {}: {e}", path.display())
    })
}

/// "clip.mp4" -> "clip.mp4.<tag>-<pid>" in the same folder (so a rename is atomic).
pub fn temp_beside(path: &Path, tag: &str) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    path.with_file_name(format!("{name}.{tag}-{}", std::process::id()))
}

/// Like temp_beside but keeps the extension last, so FFmpeg can tell the container:
/// "clip.mp4" -> "clip.partial-<pid>.mp4".
pub fn partial_beside(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    path.with_file_name(format!("{stem}.partial-{}{ext}", std::process::id()))
}

/// "TekStream 2026-12-12 20-31-05" in local time. Never contains characters Windows forbids.
pub fn timestamp_stem(prefix: &str) -> String {
    format!("{prefix} {}", chrono::Local::now().format("%Y-%m-%d %H-%M-%S"))
}

/// A path in dir that does not exist yet: "<stem>.<ext>", then "<stem> (2).<ext>", ...
pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..10_000).map(|n| dir.join(format!("{stem} ({n}).{ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// Creates dir if needed, then writes and deletes a probe file to prove we can save there.
pub fn check_writable(dir: &Path) -> crate::Result<()> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create the folder {}: {e}", dir.display()))?;
    let probe = dir.join(format!(".tekstream-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"ok").map_err(|e| format!("Cannot save files in {}: {e}", dir.display()))?;
    std::fs::remove_file(&probe).ok();
    Ok(())
}

/// Free bytes on the drive holding path (the nearest existing parent is used).
pub fn free_space(path: &Path) -> crate::Result<u64> {
    let mut p = path.to_path_buf();
    while !p.exists() {
        if !p.pop() {
            return Err(format!("{} does not exist", path.display()));
        }
    }
    free_space_impl(&p)
}

#[cfg(unix)]
fn free_space_impl(p: &Path) -> crate::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::statvfs(c.as_ptr(), &mut s) };
    if r != 0 {
        return Err(format!("Cannot read free space for {}", p.display()));
    }
    Ok(s.f_bavail as u64 * s.f_frsize as u64)
}

#[cfg(windows)]
fn free_space_impl(p: &Path) -> crate::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free: u64 = 0;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None) }.map_err(|e| format!("Cannot read free space for {}: {e}", p.display()))?;
    Ok(free)
}

#[cfg(not(any(unix, windows)))]
fn free_space_impl(_p: &Path) -> crate::Result<u64> {
    Err("free space is not available on this system".into())
}

/// 1536 -> "1.5 KB", 3_000_000_000 -> "2.8 GB".
pub fn human_bytes(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", units[i]) }
}

/// Seconds -> "1:02:03" or "02:03".
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}
