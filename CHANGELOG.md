# Changelog

## 0.1.2 — 2026-12-17
- README now shows real screenshots of the app (the studio in Ember and in Jungle, and Settings). The portable zip carries the new README. The program itself works the same as 0.1.1.

## 0.1.1 — 2026-12-15
- No MPL-2.0 code ships: option-ext is replaced by an MIT version in patches/option-ext (as in TekWave 0.2); the licence audit and deny.toml now allow MPL only for Tauri's compile-time HTML crates.
- Jungle theme accent changed to #55FF00 (was #005500); other Jungle colours unchanged.

## 0.1.0 — 2026-12-12

First public release.

- Record your screen, a window or a test pattern, and go live at the same time, with one encode.
- Crash-safe MKV or fragmented MP4, with an optional MP4 remux when you stop.
- Replay buffer (15 / 30 / 60 / 120 s) that saves a clip without stopping the recording or the stream.
- Livestream to Twitch, YouTube, Kick, X, Rumble, PeerTube or any RTMP / RTMPS server. If the network drops, TekStream reconnects with backoff while the recording keeps going.
- Stream keys live in the Windows Credential Manager (or a private file on Linux). Never in a settings file, never in logs.
- Sound mixer with live VU meters, gain, mute and noise suppression. Desktop sound (what you hear) works on Windows.
- Picture-in-picture overlay from a picture or a webcam.
- Pre-flight check before Record or Go Live.
- Scenes and profiles saved as plain JSON (without keys).
- Glass UI with Ember (default) and Jungle themes, custom colours, font family and size. Frameless 34px title bar; 4K / DPI scaling.
- Settings and About screens with GitHub and overseer.ae links. Optional "Check for updates" button (off by default; never pings on startup).
- Global hotkeys and a tray icon.
- `tekstream-cli` for diagnose, probe, sources, preflight, record and remux.
- `TekStream --diagnose` and `tekstream-cli diagnose`: 10-point self-check, exit 0 on pass, before any window opens.
- Stopping a recording or stream now works with FFmpeg installed by Chocolatey, Scoop or Winget. Those installs start the real ffmpeg.exe through a small shim; TekStream now stops the shim and the real FFmpeg together (Windows Job Object; process group elsewhere) so Stop never hangs.
- MIT licence. No account, no cloud, no telemetry.
