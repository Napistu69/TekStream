//! What can be captured: monitors and windows (Win32 EnumDisplayMonitors / EnumWindows on
//! Windows; the X11 screen on Linux), webcams, and a built-in test pattern that works anywhere
//! (used by the self-check and the tests). Each source turns into FFmpeg input arguments.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    pub index: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    /// The window handle as a number (stable while the window is open).
    pub hwnd: u64,
    pub title: String,
}

/// A video source, as saved in a scene.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum VideoSource {
    /// Moving colour bars and a clock, made by FFmpeg. Needs no screen or permissions.
    TestPattern,
    /// A whole monitor, by its desktop rectangle (physical pixels).
    Monitor { name: String, x: i32, y: i32, width: u32, height: u32 },
    /// One window. hwnd is tried first; the title is the fallback if the handle changed.
    Window { hwnd: u64, title: String },
    /// Linux/X11: a display such as ":0" (the whole screen).
    X11 { display: String },
}

impl Default for VideoSource {
    fn default() -> Self {
        VideoSource::TestPattern
    }
}

impl VideoSource {
    pub fn label(&self) -> String {
        match self {
            VideoSource::TestPattern => "Test pattern".into(),
            VideoSource::Monitor { name, width, height, .. } => format!("{name} ({width}x{height})"),
            VideoSource::Window { title, .. } => format!("Window: {title}"),
            VideoSource::X11 { display } => format!("Screen {display}"),
        }
    }

    /// FFmpeg input arguments for this source at fps frames per second.
    pub fn input_args(&self, fps: u32, test_size: (u32, u32)) -> crate::Result<Vec<String>> {
        let fps = fps.clamp(1, 240).to_string();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        Ok(match self {
            VideoSource::TestPattern => {
                let spec = format!("testsrc2=size={}x{}:rate={fps}", test_size.0, test_size.1);
                s(&["-re", "-f", "lavfi", "-i", &spec])
            }
            VideoSource::Monitor { x, y, width, height, .. } => {
                if *width == 0 || *height == 0 {
                    return Err("That monitor reports a size of zero.".into());
                }
                // gdigrab takes physical desktop coordinates; monitors left of or above the main
                // one have negative offsets. TekStream's window is per-monitor DPI aware, so the
                // numbers from EnumDisplayMonitors are already physical pixels on 4K screens.
                let size = format!("{width}x{height}");
                s(&["-thread_queue_size", "512", "-f", "gdigrab", "-framerate", &fps, "-draw_mouse", "1", "-offset_x", &x.to_string(), "-offset_y", &y.to_string(), "-video_size", &size, "-i", "desktop"])
            }
            VideoSource::Window { hwnd, title } => {
                let target = if *hwnd != 0 { format!("hwnd=0x{hwnd:x}") } else { format!("title={title}") };
                s(&["-thread_queue_size", "512", "-f", "gdigrab", "-framerate", &fps, "-draw_mouse", "1", "-i", &target])
            }
            VideoSource::X11 { display } => {
                if !display.starts_with(':') || display.len() > 24 {
                    return Err(format!("\"{display}\" is not an X11 display name like :0"));
                }
                s(&["-thread_queue_size", "512", "-f", "x11grab", "-framerate", &fps, "-draw_mouse", "1", "-i", display])
            }
        })
    }

    /// True if FFmpeg reads this live from the screen (so no -re is needed and frames can drop).
    pub fn is_live(&self) -> bool {
        !matches!(self, VideoSource::TestPattern)
    }
}

/// A webcam for the picture-in-picture overlay.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Webcam {
    /// DirectShow name on Windows ("USB Camera"), device path on Linux ("/dev/video0").
    pub id: String,
    pub label: String,
}

pub fn webcam_input_args(id: &str) -> crate::Result<Vec<String>> {
    if id.trim().is_empty() || id.contains('"') {
        return Err("No webcam chosen.".into());
    }
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    if cfg!(windows) {
        let spec = format!("video={id}");
        Ok(s(&["-thread_queue_size", "512", "-f", "dshow", "-rtbufsize", "64M", "-i", &spec]))
    } else {
        Ok(s(&["-thread_queue_size", "512", "-f", "v4l2", "-i", id]))
    }
}

/// Parses "ffmpeg -list_devices true -f dshow -i dummy" output for video devices.
/// Lines look like: [dshow @ 0x..] "USB Camera" (video)
pub fn parse_dshow_video(text: &str) -> Vec<Webcam> {
    let mut out = Vec::new();
    for line in text.lines() {
        if !line.contains("(video)") {
            continue;
        }
        if let (Some(a), Some(b)) = (line.find('"'), line.rfind('"')) {
            if b > a + 1 {
                let name = &line[a + 1..b];
                out.push(Webcam { id: name.into(), label: name.into() });
            }
        }
    }
    out
}

/// Webcams this PC has. Windows asks FFmpeg's DirectShow device list; Linux lists /dev/video*.
pub fn webcams(ffmpeg: Option<&std::path::Path>) -> Vec<Webcam> {
    if cfg!(windows) {
        let Some(ff) = ffmpeg else { return Vec::new() };
        let args = crate::ffmpeg::os(&["-hide_banner", "-nostdin", "-list_devices", "true", "-f", "dshow", "-i", "dummy"]);
        match crate::ffmpeg::run(ff, &args, std::time::Duration::from_secs(10)) {
            Ok(o) => parse_dshow_video(&o.stderr),
            Err(_) => Vec::new(),
        }
    } else {
        let mut v: Vec<Webcam> = std::fs::read_dir("/dev")
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("video")))
                    .map(|p| Webcam { id: p.display().to_string(), label: p.display().to_string() })
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct SourceList {
    pub monitors: Vec<Monitor>,
    pub windows: Vec<WindowInfo>,
    /// Linux: the X11 display, when one is running.
    pub x11: Option<String>,
    pub note: String,
}

impl SourceList {
    /// Every source as a VideoSource, test pattern first.
    pub fn all(&self) -> Vec<VideoSource> {
        let mut v = vec![VideoSource::TestPattern];
        for m in &self.monitors {
            v.push(VideoSource::Monitor { name: m.name.clone(), x: m.x, y: m.y, width: m.width, height: m.height });
        }
        if let Some(d) = &self.x11 {
            v.push(VideoSource::X11 { display: d.clone() });
        }
        for w in &self.windows {
            v.push(VideoSource::Window { hwnd: w.hwnd, title: w.title.clone() });
        }
        v
    }
}

pub fn list() -> SourceList {
    imp::list()
}

#[cfg(windows)]
mod imp {
    use super::{Monitor, SourceList, WindowInfo};
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindowVisible, GWL_EXSTYLE, MONITORINFOF_PRIMARY, WS_EX_TOOLWINDOW,
    };

    unsafe extern "system" fn monitor_cb(h: HMONITOR, _dc: HDC, _r: *mut RECT, data: LPARAM) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<Monitor>);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(h, &mut mi.monitorInfo as *mut _ as *mut _).as_bool() {
            let r = mi.monitorInfo.rcMonitor;
            let len = mi.szDevice.iter().position(|c| *c == 0).unwrap_or(mi.szDevice.len());
            let dev = String::from_utf16_lossy(&mi.szDevice[..len]);
            let index = list.len() as u32;
            let primary = mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0;
            let name = format!("Monitor {}{}", index + 1, if primary { " (main)" } else { "" });
            let _ = dev;
            list.push(Monitor { index, name, x: r.left, y: r.top, width: (r.right - r.left).max(0) as u32, height: (r.bottom - r.top).max(0) as u32, primary });
        }
        BOOL(1)
    }

    unsafe extern "system" fn window_cb(h: HWND, data: LPARAM) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<WindowInfo>);
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
            return BOOL(1);
        }
        if (GetWindowLongW(h, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW.0 != 0 {
            return BOOL(1);
        }
        let n = GetWindowTextLengthW(h);
        if n <= 0 {
            return BOOL(1);
        }
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(h, &mut buf);
        let title = String::from_utf16_lossy(&buf[..got.max(0) as usize]);
        let t = title.trim();
        if !t.is_empty() && t != "Program Manager" {
            list.push(WindowInfo { hwnd: h.0 as usize as u64, title: t.to_string() });
        }
        BOOL(1)
    }

    pub fn list() -> SourceList {
        let mut monitors: Vec<Monitor> = Vec::new();
        let mut windows: Vec<WindowInfo> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(monitor_cb), LPARAM(&mut monitors as *mut _ as isize));
            let _ = EnumWindows(Some(window_cb), LPARAM(&mut windows as *mut _ as isize));
        }
        // Main monitor first, then left to right.
        monitors.sort_by_key(|m| (!m.primary, m.x, m.y));
        for (i, m) in monitors.iter_mut().enumerate() {
            m.index = i as u32;
            m.name = format!("Monitor {}{}", i + 1, if m.primary { " (main)" } else { "" });
        }
        windows.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        let note = format!("{} monitor(s), {} window(s), Windows GDI capture", monitors.len(), windows.len());
        SourceList { monitors, windows, x11: None, note }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::SourceList;

    pub fn list() -> SourceList {
        let x11 = std::env::var("DISPLAY").ok().filter(|d| d.starts_with(':') && d.len() < 24);
        let note = match &x11 {
            Some(d) => format!("Linux: X11 screen {d} (whole screen). Monitor and window lists are a Windows feature in v0.1."),
            None => "Linux: no X11 display found. The test pattern still works. Monitor and window lists are a Windows feature in v0.1.".into(),
        };
        SourceList { monitors: Vec::new(), windows: Vec::new(), x11, note }
    }
}
