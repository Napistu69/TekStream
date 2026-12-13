// Plain logic behind the Studio window, kept free of React so it is unit-tested.
import type { Platform, PreflightReport, Profile, Scene, SourcesView, Status, StreamState, VideoSource } from "./types";

export type Badge = "IDLE" | "REC" | "LIVE" | "REPLAY";

export function badges(s: Status | null): Badge[] {
  if (!s) return ["IDLE"];
  const out = s.badges.filter((b): b is Badge => b === "IDLE" || b === "REC" || b === "LIVE" || b === "REPLAY");
  return out.length ? out : ["IDLE"];
}

/** 75.4 -> "01:15", 3725 -> "1:02:05". */
export function clock(seconds: number): string {
  const t = Math.max(0, Math.floor(seconds));
  const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), s = t % 60;
  const two = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? h + ":" + two(m) + ":" + two(s) : two(m) + ":" + two(s);
}

export function bytes(n: number): string {
  const u = ["B", "KB", "MB", "GB", "TB"];
  let v = n, i = 0;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return (i === 0 ? v.toFixed(0) : v.toFixed(1)) + " " + u[i];
}

export function kbps(k: number): string {
  return k >= 1000 ? (k / 1000).toFixed(1) + " Mb/s" : Math.round(k) + " kb/s";
}

/** dBFS (-60..0) -> 0..100 for a meter bar. */
export function meterPct(db: number): number {
  if (!Number.isFinite(db)) return 0;
  return Math.max(0, Math.min(100, ((db + 60) / 60) * 100));
}

export function streamLabel(s: StreamState): string {
  switch (s.state) {
    case "off": return "Not live";
    case "connecting": return "Connecting" + (s.attempt > 1 ? " (try " + s.attempt + ")" : "") + "...";
    case "live": return "Live";
    case "reconnecting": return "Connection lost. Retrying in " + Math.ceil(s.retry_in_s) + " s (recording keeps going)";
  }
}

/** What happens when Record or Go Live is pressed, given a pre-flight report. */
export type PreflightDecision = "start" | "confirm" | "block";
export function decide(r: PreflightReport): PreflightDecision {
  if (!r.ok || r.items.some((i) => i.level === "fail")) return "block";
  if (r.items.some((i) => i.level === "warn")) return "confirm";
  return "start";
}

/** Choosing a platform fills in its usual server (empty for platforms that give you one). */
export function choosePlatform(p: Profile, platforms: Platform[], id: string): Profile {
  const pl = platforms.find((x) => x.id === id);
  if (!pl) return p;
  return { ...p, stream: { ...p.stream, platform: id, server: pl.server } };
}

export function sourceKey(v: VideoSource): string {
  switch (v.kind) {
    case "testPattern": return "test";
    case "monitor": return "monitor:" + v.name + "@" + v.x + "," + v.y;
    case "window": return "window:" + v.hwnd;
    case "x11": return "x11:" + v.display;
  }
}

export function sourceLabel(v: VideoSource): string {
  switch (v.kind) {
    case "testPattern": return "Test pattern";
    case "monitor": return "Screen: " + v.name + " (" + v.width + "x" + v.height + ")";
    case "window": return "Window: " + v.title;
    case "x11": return "Whole X11 screen " + v.display;
  }
}

/** Every pickable video source, the scene's current one first if it is no longer listed. */
export function videoChoices(src: SourcesView | null, current: VideoSource): VideoSource[] {
  const list: VideoSource[] = [{ kind: "testPattern" }];
  if (src) {
    for (const m of src.video.monitors) list.push({ kind: "monitor", name: m.name, x: m.x, y: m.y, width: m.width, height: m.height });
    if (src.video.x11) list.push({ kind: "x11", display: src.video.x11 });
    for (const w of src.video.windows) list.push({ kind: "window", hwnd: w.hwnd, title: w.title });
  }
  if (!list.some((v) => sourceKey(v) === sourceKey(current))) list.unshift(current);
  return list;
}

export function newScene(existing: Scene[]): Scene {
  let n = existing.length + 1;
  while (existing.some((s) => s.name === "Scene " + n)) n++;
  return { name: "Scene " + n, video: { kind: "testPattern" }, pip: null };
}
