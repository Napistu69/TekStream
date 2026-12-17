# TekStream

**Record your screen and go live at the same time — offline, MIT-licensed, for Windows.**

TekStream is a screen recorder and livestreamer for the TekTribe. One encode feeds the recording, the livestream and the replay buffer. No account, no cloud, no telemetry. Your stream key stays in the Windows Credential Manager. FFmpeg is a separate program you install yourself; TekStream never downloads it and never asks it for a GPL-only encoder.

- GitHub: https://github.com/Napistu69/TekStream
- TekTribe: https://overseer.ae

## Screenshots

Captured from the real app (TekStream 0.1.1) on a Linux test machine, with the built-in test pattern as the preview. On Windows the capture and desktop sound choices differ, but the look is the same.

| Studio, Ember | Studio, Jungle |
|---|---|
| ![TekStream studio in the Ember theme, showing the test pattern preview, sound mixer and output controls](docs/shots/main-ember.png) | ![TekStream studio in the Jungle theme](docs/shots/main-jungle.png) |

![TekStream Settings in the Ember theme, showing theme, font, FFmpeg, hotkeys and window options](docs/shots/settings.png)

## What it does

- **Record** a screen, a window or a test pattern into a crash-safe MKV (or fragmented MP4). Optionally remux to MP4 when you stop.
- **Go live** to Twitch, YouTube, Kick, X, Rumble, PeerTube or any RTMP / RTMPS server, while the recording keeps going. If the network drops, TekStream reconnects with backoff without interrupting the recording.
- **Replay buffer** (15 / 30 / 60 / 120 seconds): save the last moments as a clip without stopping.
- **Sound mixer** with live VU meters, gain, mute and noise suppression. Desktop sound (what you hear) works on Windows.
- **Picture-in-picture** from a picture or a webcam.
- **Pre-flight check** before Record or Go Live.
- **Scenes and profiles** saved as plain JSON (without keys).
- **Glass UI** with Ember (default) and Jungle themes, custom colours, font family and size. Frameless 34px title bar; 4K / DPI scaling.
- **Settings and About** with GitHub and overseer.ae links. Optional "Check for updates" button (off by default; TekStream never goes online by itself).
- **`tekstream-cli`** for diagnose, probe, sources, preflight, record and remux.
- **`TekStream --diagnose`**: 10-point self-check, exit 0 on pass, before any window opens.

## Install (Windows)

1. Install [FFmpeg](https://ffmpeg.org/download.html) and put `ffmpeg.exe` on your PATH, or next to `TekStream.exe`.
2. Download either:
   - **Installer**: `TekStream_0.1.1_x64-setup.exe` (updates in place without breaking shortcuts), or
   - **Portable zip**: `TekStream-0.1.1-windows-portable.zip` (no install; unzip and run).
3. Check the download against `TekStream-0.1.1-SHA256SUMS.txt`.
4. Optional: run `TekStream.exe --diagnose` or `tekstream-cli.exe diagnose`. Exit code 0 means all 10 checks passed.

## Use

1. Choose a scene and a capture source (a screen, a window, or the test pattern).
2. Set the microphone and desktop sound in the mixer.
3. Pick a size, FPS, bitrate and encoder (or leave "Best available").
4. Click **Record**, or paste your stream key under **Go Live** and go live. The pre-flight check runs first.
5. Turn on the **replay buffer** to keep the last N seconds; **Save replay** writes a clip.

Settings (theme, font, FFmpeg path, hotkeys, preview, tray) and About live in the title bar.

## Command line

```
tekstream-cli diagnose
tekstream-cli probe [--json]
tekstream-cli sources [--json]
tekstream-cli preflight --source test --out C:\Videos\TekStream
tekstream-cli record --seconds 30 --source test --size 1280x720 --audio tone --out C:\Videos\TekStream
tekstream-cli remux "recording.mkv" "recording.mp4"
```

## Licence

MIT. Copyright 2026 Napištu / TekTribe Ecosystem. See [LICENSE](LICENSE), [NOTICE](NOTICE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Build from source

Needs Rust (stable), Node.js 22+, and the system libraries Tauri asks for on your OS.

```
npm ci
npm test
npm run build
cargo test --workspace
cargo deny check licenses
npx tauri build --bundles nsis   # Windows installer
```

`cargo deny` and the self-check refuse networking crates (reqwest, hyper, ureq, …) and GPL/AGPL/LGPL crates.
