//! App look and behaviour (theme, text, FFmpeg path, hotkeys), saved as settings.json.
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const FONTS: [&str; 6] = ["Segoe UI", "Inter", "Calibri", "Verdana", "Atkinson Hyperlegible", "System"];
pub const MIN_FONT: u32 = 11;
pub const MAX_FONT: u32 = 24;

/// The two built-in themes. Ember is the default and is named simply "Ember".
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThemePreset {
    pub id: &'static str,
    pub label: &'static str,
    pub text: &'static str,
    pub accent: &'static str,
    pub background: &'static str,
    pub button: &'static str,
}

pub const THEMES: [ThemePreset; 2] = [
    ThemePreset { id: "ember", label: "Ember", text: "#f7ebdf", accent: "#d9a441", background: "#2c140e", button: "#e5573b" },
    ThemePreset { id: "jungle", label: "Jungle", text: "#ffffff", accent: "#55ff00", background: "#00aa00", button: "#00ff7f" },
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct CustomColors {
    pub text: Option<String>,
    pub accent: Option<String>,
    pub background: Option<String>,
    pub button: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Hotkeys {
    pub record: String,
    pub save_replay: String,
    pub stream: String,
    pub mute_mic: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys { record: "Ctrl+Shift+F9".into(), save_replay: "Ctrl+Shift+F10".into(), stream: "Ctrl+Shift+F11".into(), mute_mic: "Ctrl+Shift+F8".into() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// "ember" (default), "jungle" or "custom".
    pub theme: String,
    pub custom: CustomColors,
    pub font_family: String,
    pub font_size: u32,
    /// Full path to ffmpeg(.exe); empty = look next to TekStream and on PATH.
    pub ffmpeg_path: String,
    /// Off by default. When on, About shows a button that opens the GitHub releases page in your
    /// browser. TekStream itself never checks anything online, and never on startup.
    pub update_check: bool,
    pub hotkeys: Hotkeys,
    pub hotkeys_enabled: bool,
    pub preview: bool,
    pub preview_fps: u32,
    pub close_to_tray: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "ember".into(),
            custom: CustomColors::default(),
            font_family: "Segoe UI".into(),
            font_size: 14,
            ffmpeg_path: String::new(),
            update_check: false,
            hotkeys: Hotkeys::default(),
            hotkeys_enabled: true,
            preview: true,
            preview_fps: 4,
            close_to_tray: false,
        }
    }
}

fn hex_or_none(v: &Option<String>) -> Option<String> {
    v.as_ref().filter(|s| s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())).map(|s| s.to_ascii_lowercase())
}

/// Checks a hotkey like "Ctrl+Shift+F9": at least one modifier and one key.
pub fn valid_hotkey(s: &str) -> bool {
    let parts: Vec<String> = s.split('+').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return false;
    }
    let mods = ["ctrl", "control", "shift", "alt", "super", "win", "cmd", "meta"];
    let (key, ms) = parts.split_last().unwrap();
    ms.iter().all(|m| mods.contains(&m.as_str())) && !mods.contains(&key.as_str())
}

impl Settings {
    pub fn normalized(mut self) -> Settings {
        let d = Settings::default();
        let t = self.theme.trim().to_ascii_lowercase();
        self.theme = match t.as_str() {
            "ember" | "tektribe ember" => "ember".into(),
            "jungle" => "jungle".into(),
            "custom" => "custom".into(),
            _ => d.theme.clone(),
        };
        if !FONTS.contains(&self.font_family.as_str()) {
            self.font_family = d.font_family.clone();
        }
        self.font_size = self.font_size.clamp(MIN_FONT, MAX_FONT);
        self.custom = CustomColors { text: hex_or_none(&self.custom.text), accent: hex_or_none(&self.custom.accent), background: hex_or_none(&self.custom.background), button: hex_or_none(&self.custom.button) };
        self.ffmpeg_path = self.ffmpeg_path.trim().to_string();
        self.preview_fps = self.preview_fps.clamp(1, 15);
        let h = &mut self.hotkeys;
        for (v, dv) in [(&mut h.record, &d.hotkeys.record), (&mut h.save_replay, &d.hotkeys.save_replay), (&mut h.stream, &d.hotkeys.stream), (&mut h.mute_mic, &d.hotkeys.mute_mic)] {
            if !valid_hotkey(v) {
                *v = dv.clone();
            }
        }
        self
    }

    pub fn load(path: &Path) -> Settings {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<Settings>(&s).ok()).unwrap_or_default().normalized()
    }

    pub fn save(&self, path: &Path) -> crate::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::util::atomic_write(path, text.as_bytes())
    }
}
