//! Livestream destinations, address checks, stream-key redaction and the reconnect backoff.
use std::time::Duration;

use serde::Serialize;

#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Platform {
    pub id: &'static str,
    pub label: &'static str,
    /// The usual ingest server. Empty means "paste the one from your dashboard".
    pub server: &'static str,
    pub server_hint: &'static str,
    /// Highest video bitrate the platform recommends for H.264, in kbps.
    pub max_video_kbps: u32,
    pub key_hint: &'static str,
}

/// Presets. Servers change; every one can be edited, and TekStream never fetches lists online.
pub const PLATFORMS: [Platform; 7] = [
    Platform { id: "twitch", label: "Twitch", server: "rtmp://live.twitch.tv/app", server_hint: "Twitch picks the closest ingest for this address. RTMPS: rtmps://live.twitch.tv:443/app", max_video_kbps: 6000, key_hint: "Creator Dashboard > Settings > Stream > Primary Stream key" },
    Platform { id: "youtube", label: "YouTube", server: "rtmps://a.rtmps.youtube.com:443/live2", server_hint: "YouTube Studio > Go live > Stream > Stream URL (RTMPS shown; rtmp://a.rtmp.youtube.com/live2 also works)", max_video_kbps: 12000, key_hint: "YouTube Studio > Go live > Stream key" },
    Platform { id: "kick", label: "Kick", server: "", server_hint: "Kick > Dashboard > Settings > Stream URL (starts with rtmps://)", max_video_kbps: 8000, key_hint: "Kick > Dashboard > Settings > Stream Key" },
    Platform { id: "x", label: "X", server: "", server_hint: "X Media Studio > Producer > Sources > RTMP URL", max_video_kbps: 9000, key_hint: "X Media Studio > Producer > Sources > Stream key" },
    Platform { id: "rumble", label: "Rumble", server: "", server_hint: "Rumble > Go Live > Stream URL (RTMP)", max_video_kbps: 8000, key_hint: "Rumble > Go Live > Stream key" },
    Platform { id: "peertube", label: "PeerTube", server: "", server_hint: "Your PeerTube instance > Go live > RTMP URL, e.g. rtmp://your.instance:1935/live", max_video_kbps: 8000, key_hint: "Your PeerTube live video > Live stream key" },
    Platform { id: "custom", label: "Custom RTMP / RTMPS", server: "", server_hint: "Any RTMP or RTMPS server, for example your own MediaMTX or Owncast", max_video_kbps: 50000, key_hint: "The stream key or name your server expects (may be empty)" },
];

pub fn platform(id: &str) -> Option<Platform> {
    PLATFORMS.iter().copied().find(|p| p.id == id)
}

/// Accepts rtmp:// and rtmps:// addresses with a host; refuses anything else. Returns the
/// address trimmed of spaces and trailing slashes.
pub fn validate_server(url: &str) -> crate::Result<String> {
    let u = url.trim().trim_end_matches('/');
    let lower = u.to_ascii_lowercase();
    let rest = lower.strip_prefix("rtmp://").or_else(|| lower.strip_prefix("rtmps://")).ok_or("The server address must start with rtmp:// or rtmps://")?;
    let host = rest.split(['/', ':']).next().unwrap_or("");
    if host.is_empty() {
        return Err("The server address has no host name.".into());
    }
    if u.chars().any(|c| c.is_whitespace() || c == '"' || c == '\'' || c.is_control()) {
        return Err("The server address contains spaces or quotes.".into());
    }
    Ok(u.to_string())
}

/// Stream keys are pasted, so trim them; refuse spaces and control characters inside.
pub fn validate_key(key: &str) -> crate::Result<String> {
    let k = key.trim();
    if k.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("The stream key has spaces or line breaks inside. Copy it again.".into());
    }
    if k.len() > 512 {
        return Err("The stream key is too long.".into());
    }
    Ok(k.to_string())
}

/// server + "/" + key, as RTMP expects.
pub fn full_url(server: &str, key: &str) -> crate::Result<String> {
    let s = validate_server(server)?;
    let k = validate_key(key)?;
    Ok(if k.is_empty() { s } else { format!("{s}/{k}") })
}

pub const MASK: &str = "[stream key hidden]";

/// Hides stream keys in any text before it is shown, logged or saved.
#[derive(Clone, Debug, Default)]
pub struct Redactor {
    secrets: Vec<String>,
}

impl Redactor {
    pub fn new() -> Redactor {
        Redactor::default()
    }

    pub fn with_secret(mut self, s: &str) -> Redactor {
        self.add(s);
        self
    }

    pub fn add(&mut self, s: &str) {
        let s = s.trim();
        // Very short "keys" would blank out ordinary words.
        if s.len() >= 4 && !self.secrets.iter().any(|x| x == s) {
            self.secrets.push(s.to_string());
            self.secrets.sort_by_key(|x| std::cmp::Reverse(x.len()));
        }
    }

    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        for s in &self.secrets {
            out = out.replace(s.as_str(), MASK);
        }
        redact_urls(&out)
    }
}

/// Also hides whatever follows the application part of any rtmp(s) address in text, so a key we
/// were never told about still cannot leak: rtmp://host/app/KEY -> rtmp://host/app/[stream key hidden].
pub fn redact_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(i) = lower.find("rtmp") else {
            out.push_str(rest);
            break;
        };
        let after = &lower[i..];
        let scheme_len = if after.starts_with("rtmps://") { 8 } else if after.starts_with("rtmp://") { 7 } else { 0 };
        if scheme_len == 0 {
            out.push_str(&rest[..i + 4]);
            rest = &rest[i + 4..];
            continue;
        }
        out.push_str(&rest[..i]);
        let url_part = &rest[i..];
        let end = url_part.find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '>' || c == ')').unwrap_or(url_part.len());
        let url = &url_part[..end];
        // scheme://host[:port]/app/KEY...
        let body = &url[scheme_len..];
        let mut segs = body.splitn(3, '/');
        let host = segs.next().unwrap_or("");
        let app = segs.next();
        let key = segs.next();
        out.push_str(&url[..scheme_len]);
        out.push_str(host);
        if let Some(a) = app {
            out.push('/');
            out.push_str(a);
        }
        if let Some(k) = key {
            out.push('/');
            out.push_str(if k.is_empty() || k == MASK || k.starts_with('[') { k } else { MASK });
        }
        rest = &url_part[end..];
    }
    out
}

/// Reconnect delays: 1, 2, 4, 8, 16, 30, 30, ... seconds.
pub fn backoff(attempt: u32) -> Duration {
    let secs = 1u64 << attempt.min(5);
    Duration::from_secs(secs.min(30))
}

/// A connection that stayed up this long resets the backoff to the first step.
pub const STABLE_AFTER: Duration = Duration::from_secs(60);
