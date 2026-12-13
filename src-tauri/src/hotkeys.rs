//! Global hotkeys (Record, Save Replay, Stream, Mute Mic) through the global-hotkey crate.
//! The manager must live on the main (window) thread, so it is kept in a thread-local and
//! changed only through run_on_main_thread. Presses arrive on a channel read by one thread.
use std::cell::RefCell;
use std::sync::Mutex;

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tauri::{AppHandle, Emitter};
use tekstream_core::settings::{Hotkeys, Settings};

use crate::{perform, Action};

thread_local! {
    static MANAGER: RefCell<Option<(GlobalHotKeyManager, Vec<HotKey>)>> = const { RefCell::new(None) };
}

static ACTIONS: Mutex<Vec<(u32, Action)>> = Mutex::new(Vec::new());

/// "Ctrl+Shift+F9" -> a hotkey. "Win" is accepted for the Windows key.
pub fn parse(s: &str) -> Result<HotKey, String> {
    let norm: Vec<String> = s
        .split('+')
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(|p| match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Control".to_string(),
            "win" | "super" | "meta" | "cmd" => "Super".to_string(),
            "shift" => "Shift".to_string(),
            "alt" => "Alt".to_string(),
            _ => p.to_string(),
        })
        .collect();
    norm.join("+").parse::<HotKey>().map_err(|e| format!("\"{s}\" is not a hotkey TekStream understands ({e})"))
}

/// The four actions with the keys the user chose.
pub fn plan(h: &Hotkeys) -> [(Action, &str); 4] {
    [(Action::Record, h.record.as_str()), (Action::SaveReplay, h.save_replay.as_str()), (Action::Stream, h.stream.as_str()), (Action::MuteMic, h.mute_mic.as_str())]
}

/// Main thread only. Returns plain-words problems (a key already taken by another app, etc.).
fn register(settings: &Settings) -> Vec<String> {
    MANAGER.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.is_none() {
            match GlobalHotKeyManager::new() {
                Ok(m) => *cell = Some((m, Vec::new())),
                Err(e) => return vec![format!("Hotkeys are unavailable on this desktop: {e}")],
            }
        }
        let (mgr, current) = cell.as_mut().expect("manager");
        let _ = mgr.unregister_all(current);
        current.clear();
        let mut actions = ACTIONS.lock().unwrap_or_else(|p| p.into_inner());
        actions.clear();
        if !settings.hotkeys_enabled {
            return Vec::new();
        }
        let mut problems = Vec::new();
        for (action, keys) in plan(&settings.hotkeys) {
            match parse(keys).and_then(|hk| mgr.register(hk).map(|_| hk).map_err(|e| format!("{keys} could not be used (another app may have it): {e}"))) {
                Ok(hk) => {
                    current.push(hk);
                    actions.push((hk.id(), action));
                }
                Err(e) => problems.push(e),
            }
        }
        problems
    })
}

/// Called from setup (already on the main thread).
pub fn register_on_main(app: &AppHandle, settings: &Settings) {
    for p in register(settings) {
        let _ = app.emit("tekstream://toast", serde_json::json!({ "ok": false, "text": p }));
        eprintln!("TekStream: {p}");
    }
}

/// After Settings are saved (from any thread).
pub fn reregister(app: &AppHandle, settings: &Settings) {
    let (a, s) = (app.clone(), settings.clone());
    let _ = app.run_on_main_thread(move || register_on_main(&a, &s));
}

pub fn listen(app: AppHandle) {
    std::thread::spawn(move || {
        let rx = GlobalHotKeyEvent::receiver();
        while let Ok(ev) = rx.recv() {
            if ev.state() != HotKeyState::Pressed {
                continue;
            }
            let found = ACTIONS.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(id, _)| *id == ev.id()).map(|(_, a)| *a);
            if let Some(a) = found {
                perform(&app, a);
            }
        }
    });
}
