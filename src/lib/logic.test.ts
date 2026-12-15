import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { COMMANDS, LINKS } from "./api";
import { DEFAULT_SETTINGS, THEMES, normalizeSettings, resolveTheme, themeKey, readableAccent, contrastRatio } from "./theme";
import { badges, bytes, choosePlatform, clock, decide, kbps, meterPct, newScene, sourceKey, streamLabel, videoChoices } from "./studio";
import type { PreflightReport, Profile, SourcesView, Status } from "./types";

const lib = readFileSync(new URL("../../src-tauri/src/lib.rs", import.meta.url), "utf8");
const settingsRs = readFileSync(new URL("../../crates/tekstream-core/src/settings.rs", import.meta.url), "utf8");
const conf = JSON.parse(readFileSync(new URL("../../src-tauri/tauri.conf.json", import.meta.url), "utf8"));
const css = readFileSync(new URL("../styles.css", import.meta.url), "utf8");

describe("bridge", () => {
  it("every command the window calls is registered in lib.rs, and nothing extra", () => {
    const m = /generate_handler!\[([\s\S]*?)\]/.exec(lib);
    expect(m).toBeTruthy();
    const registered = m![1].split(",").map((s) => s.trim()).filter(Boolean).sort();
    expect([...COMMANDS].sort()).toEqual(registered);
  });
  it("links are the two TekTribe homes", () => {
    expect(LINKS.github).toBe("https://github.com/Napistu69/TekStream");
    expect(LINKS.overseer).toBe("https://overseer.ae");
  });
  it("the window is frameless and offline", () => {
    expect(conf.productName).toBe("TekStream");
    expect(conf.app.windows[0].decorations).toBe(false);
    expect(conf.bundle.targets).toEqual(["nsis"]);
    expect(conf.app.security.csp).not.toMatch(/https:|ws:/);
  });
  it("the title bar is 34px and the title is split gold/ember", () => {
    expect(css).toMatch(/\.titlebar \{[^}]*height: 34px/);
    expect(css).toContain(".tb-title .tek { color: #D9A441; }".replace(".tb-title .tek", ".brand .tek, .tb-title .tek"));
    expect(css).toContain(".tb-title .stream { color: #E5573B; }");
  });
});

describe("themes", () => {
  it("Ember is the default and is named simply Ember", () => {
    expect(DEFAULT_SETTINGS.theme).toBe("ember");
    expect(THEMES.ember.label).toBe("Ember");
    expect(JSON.stringify(THEMES)).not.toContain("TekTribe Ember");
    expect(themeKey("TekTribe Ember")).toBe("ember");
  });
  it("Jungle uses exactly the four colours Napištu chose", () => {
    const j = THEMES.jungle.vars;
    expect([j.text, j.accent, j.bg3, j.button]).toEqual(["#ffffff", "#55ff00", "#00aa00", "#00ff7f"]);
    expect(settingsRs).toContain('text: "#ffffff", accent: "#55ff00", background: "#00aa00", button: "#00ff7f"');
  });
  it("normalizes like the Rust side and keeps update checks off", () => {
    const s = normalizeSettings({ theme: "Jungle" as never, fontSize: 99, custom: { text: "#ABCDEF", accent: "red", background: null, button: null } });
    expect(s.theme).toBe("jungle");
    expect(s.fontSize).toBe(24);
    expect(s.custom.text).toBe("#abcdef");
    expect(s.custom.accent).toBeNull();
    expect(normalizeSettings({}).updateCheck).toBe(false);
    expect(normalizeSettings({ updateCheck: "yes" as never }).updateCheck).toBe(false);
  });
  it("custom colours override the preset and stay readable", () => {
    const v = resolveTheme(normalizeSettings({ theme: "custom", custom: { text: null, accent: "#123456", background: "#f0f0f0", button: "#00ff7f" } }));
    expect(v.light).toBe(true);
    expect(v.button).toBe("#00ff7f");
    expect(contrastRatio(readableAccent("#123456", "#f0f0f0", v.text), "#f0f0f0")).toBeGreaterThanOrEqual(4.5);
  });
});

const baseStatus: Status = {
  badges: ["IDLE"], encoderRunning: false, encoder: null, recording: null, replay: null, stream: { state: "off" }, streamReconnects: 0,
  progress: { frame: 0, fps: 0, bitrateKbps: 0, outTimeMs: 0, dropFrames: 0, dupFrames: 0, speed: 0, totalSize: 0, ended: false }, saved: [], log: [], previewRunning: false,
};

describe("studio logic", () => {
  it("badges", () => {
    expect(badges(null)).toEqual(["IDLE"]);
    expect(badges({ ...baseStatus, badges: ["REC", "LIVE", "REPLAY"] })).toEqual(["REC", "LIVE", "REPLAY"]);
    expect(badges({ ...baseStatus, badges: [] })).toEqual(["IDLE"]);
  });
  it("numbers in plain words", () => {
    expect(clock(75.4)).toBe("01:15");
    expect(clock(3725)).toBe("1:02:05");
    expect(bytes(1536)).toBe("1.5 KB");
    expect(kbps(6000)).toBe("6.0 Mb/s");
    expect(kbps(800)).toBe("800 kb/s");
    expect(meterPct(-120)).toBe(0);
    expect(meterPct(0)).toBe(100);
    expect(meterPct(-30)).toBe(50);
  });
  it("stream states read plainly and promise the recording keeps going", () => {
    expect(streamLabel({ state: "live", since_s: 3 })).toBe("Live");
    expect(streamLabel({ state: "reconnecting", attempt: 2, retry_in_s: 3.2 })).toContain("recording keeps going");
  });
  it("pre-flight decides start, confirm or block", () => {
    const r = (levels: ("pass" | "warn" | "fail")[], ok = true): PreflightReport => ({ ok, encoder: "h264_nvenc", items: levels.map((level, i) => ({ name: "x" + i, level, detail: "" })) });
    expect(decide(r(["pass", "pass"]))).toBe("start");
    expect(decide(r(["pass", "warn"]))).toBe("confirm");
    expect(decide(r(["pass", "fail"], false))).toBe("block");
  });
  it("choosing a platform fills its server", () => {
    const p = { stream: { platform: "custom", server: "rtmp://x", keyRef: "k" } } as Profile;
    const out = choosePlatform(p, [{ id: "youtube", label: "YouTube", server: "rtmps://a.rtmps.youtube.com:443/live2", serverHint: "", maxVideoKbps: 12000, keyHint: "" }], "youtube");
    expect(out.stream.server).toBe("rtmps://a.rtmps.youtube.com:443/live2");
    expect(out.stream.keyRef).toBe("k");
  });
  it("source choices keep a missing current source and list screens and windows", () => {
    const src: SourcesView = { video: { monitors: [{ index: 1, name: "DISPLAY1", x: 0, y: 0, width: 3840, height: 2160, primary: true }], windows: [{ hwnd: 42, title: "Game" }], x11: null, note: "" }, audio: { host: "WASAPI", inputs: [], outputs: [], loopbackSupported: true }, webcams: [] };
    const gone = { kind: "window" as const, hwnd: 7, title: "Closed" };
    const c = videoChoices(src, gone);
    expect(c.map(sourceKey)).toEqual(["window:7", "test", "monitor:DISPLAY1@0,0", "window:42"]);
    expect(newScene([{ name: "Scene 2", video: { kind: "testPattern" }, pip: null }]).name).toBe("Scene 3");
  });
});
