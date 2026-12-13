import type { Settings, ThemeName } from "./types";

export const BRAND = { gold: "#D9A441", ember: "#E5573B" } as const;

export interface ThemeVars {
  bg1: string; bg2: string; bg3: string;
  panel: string; panelStrong: string; border: string;
  text: string; muted: string; accent: string; accent2: string;
  button: string; buttonText: string; field: string; light: boolean;
  desk: string;
  accentText?: string;
}

/** The built-in themes. The default is named simply "Ember". */
export const THEMES: Record<"ember" | "jungle", { label: string; vars: ThemeVars }> = {
  ember: {
    label: "Ember",
    vars: { bg1: "#140b09", bg2: "#2c140e", bg3: "#5c2615", panel: "rgba(255, 236, 214, 0.07)", panelStrong: "rgba(255, 236, 214, 0.12)", border: "rgba(217, 164, 65, 0.30)", text: "#f7ebdf", muted: "#cdb9a8", accent: BRAND.gold, accent2: BRAND.ember, button: BRAND.ember, buttonText: "#1b0d08", field: "rgba(12, 6, 4, 0.45)", light: false, desk: "rgba(10, 5, 3, 0.35)" },
  },
  jungle: {
    // Text #FFFFFF, Accent #005500, Background #00AA00, Buttons #00FF7F, as deep forest-green glass.
    label: "Jungle",
    vars: { bg1: "#002a00", bg2: "#005e00", bg3: "#00aa00", panel: "rgba(0, 24, 0, 0.30)", panelStrong: "rgba(0, 24, 0, 0.42)", border: "rgba(0, 255, 127, 0.30)", text: "#ffffff", muted: "#d2f2d2", accent: "#005500", accent2: "#00ff7f", button: "#00ff7f", buttonText: "#062b12", field: "rgba(0, 20, 0, 0.5)", light: false, desk: "rgba(0, 18, 0, 0.38)" },
  },
};

/** Same list as FONTS in crates/tekstream-core/src/settings.rs. */
export const FONT_FAMILIES = ["Segoe UI", "Inter", "Calibri", "Verdana", "Atkinson Hyperlegible", "System"];
export const MIN_FONT = 11;
export const MAX_FONT = 24;

/** Same defaults as Settings::default() in crates/tekstream-core/src/settings.rs. */
export const DEFAULT_SETTINGS: Settings = {
  theme: "ember",
  custom: { text: null, accent: null, background: null, button: null },
  fontFamily: "Segoe UI",
  fontSize: 14,
  ffmpegPath: "",
  updateCheck: false,
  hotkeys: { record: "Ctrl+Shift+F9", saveReplay: "Ctrl+Shift+F10", stream: "Ctrl+Shift+F11", muteMic: "Ctrl+Shift+F8" },
  hotkeysEnabled: true,
  preview: true,
  previewFps: 4,
  closeToTray: false,
};

/** Theme key for a saved value. Accepts keys and labels, old or new ("TekTribe Ember" -> "ember"). */
export function themeKey(saved: unknown): ThemeName {
  if (typeof saved !== "string") return "ember";
  const v = saved.trim().toLowerCase();
  if (v === "ember" || v === "jungle" || v === "custom") return v;
  return "ember";
}

const clampInt = (v: unknown, lo: number, hi: number, d: number) => { const n = Number(v); return Number.isFinite(n) ? Math.min(hi, Math.max(lo, Math.round(n))) : d; };

/** Same rules as Settings::normalized() on the Rust side. */
export function normalizeSettings(s: Partial<Settings> | null | undefined): Settings {
  const merged: Settings = { ...DEFAULT_SETTINGS, ...(s ?? {}), custom: { ...DEFAULT_SETTINGS.custom, ...(s?.custom ?? {}) }, hotkeys: { ...DEFAULT_SETTINGS.hotkeys, ...(s?.hotkeys ?? {}) } };
  merged.theme = themeKey(merged.theme);
  merged.fontSize = clampInt(merged.fontSize, MIN_FONT, MAX_FONT, DEFAULT_SETTINGS.fontSize);
  merged.previewFps = clampInt(merged.previewFps, 1, 15, DEFAULT_SETTINGS.previewFps);
  merged.updateCheck = merged.updateCheck === true;
  merged.ffmpegPath = typeof merged.ffmpegPath === "string" ? merged.ffmpegPath.trim() : "";
  if (!FONT_FAMILIES.includes(merged.fontFamily)) merged.fontFamily = DEFAULT_SETTINGS.fontFamily;
  for (const k of ["text", "accent", "background", "button"] as const) {
    const v = merged.custom[k];
    merged.custom[k] = typeof v === "string" && /^#[0-9a-f]{6}$/i.test(v) ? v.toLowerCase() : null;
  }
  return merged;
}

function hexToRgb(hex: string): [number, number, number] {
  const h = hex.replace("#", "");
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)) as [number, number, number];
}
function rgbToHex([r, g, b]: number[]): string {
  return "#" + [r, g, b].map((v) => Math.round(Math.min(255, Math.max(0, v))).toString(16).padStart(2, "0")).join("");
}
export function mix(a: string, b: string, t: number): string {
  const x = hexToRgb(a), y = hexToRgb(b);
  return rgbToHex(x.map((v, i) => v + (y[i] - v) * t));
}
export function luminance(hex: string): number {
  const [r, g, b] = hexToRgb(hex).map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
export function contrastRatio(a: string, b: string): number {
  const [l1, l2] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (l1 + 0.05) / (l2 + 0.05);
}
export function readableOn(bg: string): string {
  return contrastRatio(bg, "#111111") >= contrastRatio(bg, "#ffffff") ? "#111111" : "#ffffff";
}

/** Final colours: the preset, then any custom colours on top. */
export function resolveTheme(s: Settings): ThemeVars {
  const base = { ...THEMES[s.theme === "jungle" ? "jungle" : "ember"].vars };
  const c = s.theme === "custom" ? s.custom : { text: null, accent: null, background: null, button: null };
  if (c.background) {
    const light = luminance(c.background) > 0.4;
    base.bg1 = mix(c.background, light ? "#ffffff" : "#000000", 0.45);
    base.bg2 = c.background;
    base.bg3 = mix(c.background, BRAND.ember, 0.25);
    base.light = light;
    if (!c.text) base.text = light ? "#22140c" : "#f7ebdf";
    base.muted = mix(base.text, c.background, 0.35);
    base.panel = light ? "rgba(255, 255, 255, 0.55)" : "rgba(255, 236, 214, 0.07)";
    base.panelStrong = light ? "rgba(255, 255, 255, 0.78)" : "rgba(255, 236, 214, 0.12)";
    base.field = light ? "rgba(255, 255, 255, 0.7)" : "rgba(10, 6, 4, 0.45)";
    base.desk = light ? "rgba(0, 0, 0, 0.08)" : "rgba(0, 0, 0, 0.3)";
  }
  if (c.text) { base.text = c.text; base.muted = mix(c.text, base.bg2, 0.3); }
  if (c.accent) base.accent = c.accent;
  if (c.button) { base.button = c.button; base.buttonText = readableOn(c.button); base.accent2 = c.button; }
  base.accentText = readableAccent(base.accent, base.bg2, base.text);
  return base;
}

/** The accent, nudged toward the text colour until it reads clearly (4.5:1) on the background. */
export function readableAccent(accent: string, bg: string, text: string): string {
  for (let t = 0; t <= 1.0001; t += 0.1) {
    const c = t === 0 ? accent : mix(accent, text, t);
    if (contrastRatio(c, bg) >= 4.5) return c;
  }
  return text;
}

export function fontStack(family: string): string {
  const fallback = '"Segoe UI", system-ui, -apple-system, "Noto Sans", Ubuntu, Cantarell, sans-serif';
  if (family === "System") return fallback;
  return '"' + family + '", ' + fallback;
}

export function applyTheme(s: Settings, el: HTMLElement = document.documentElement): ThemeVars {
  const v = resolveTheme(s);
  const set = (k: string, val: string) => el.style.setProperty(k, val);
  set("--bg1", v.bg1); set("--bg2", v.bg2); set("--bg3", v.bg3);
  set("--panel", v.panel); set("--panel-strong", v.panelStrong); set("--border", v.border);
  set("--text", v.text); set("--muted", v.muted); set("--accent", v.accent); set("--accent-text", v.accentText ?? v.accent); set("--accent2", v.accent2);
  set("--button", v.button); set("--button-text", v.buttonText); set("--field", v.field); set("--desk", v.desk);
  set("--font", fontStack(s.fontFamily)); set("--font-size", s.fontSize + "px");
  el.dataset.light = v.light ? "1" : "0";
  return v;
}
