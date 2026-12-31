// Builds the app's palette from a desktop theme's three main colors, so it
// matches the rest of an Omarchy desktop, light or dark. Without one, the
// palette in styles.css applies.

import type { DesktopTheme } from "./types";

type Rgb = [number, number, number];

const parse = (hex: string): Rgb => [1, 3, 5].map((i) => Number.parseInt(hex.slice(i, i + 2), 16)) as Rgb;
const format = (rgb: Rgb) => `#${rgb.map((v) => Math.round(v).toString(16).padStart(2, "0")).join("")}`;
const mix = (a: Rgb, b: Rgb, amount: number) => a.map((v, i) => v + (b[i]! - v) * amount) as Rgb;

const BLACK: Rgb = [0, 0, 0];
const WHITE: Rgb = [255, 255, 255];

function luminance(rgb: Rgb): number {
  const [r, g, b] = rgb.map((v) => {
    const c = v / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as Rgb;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** WCAG contrast, 1 to 21. */
export function contrast(a: Rgb, b: Rgb): number {
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

/** `color`, moved towards white or black until it stands out from `background`. */
function readable(color: Rgb, background: Rgb, target: number): Rgb {
  const away = contrast(WHITE, background) > contrast(BLACK, background) ? WHITE : BLACK;
  for (let amount = 0; amount < 1; amount += 0.05) {
    const next = mix(color, away, amount);
    if (contrast(next, background) >= target) return next;
  }
  return away;
}

/** Hue in degrees, and how colorful it is (0 to 1). */
function hue([r, g, b]: Rgb): [number, number] {
  const max = Math.max(r, g, b);
  const range = max - Math.min(r, g, b);
  if (!range) return [0, 0];
  const h = max === r ? ((g - b) / range) % 6 : max === g ? (b - r) / range + 2 : (r - g) / range + 4;
  return [(h * 60 + 360) % 360, range / max];
}

const distance = (a: Rgb, b: Rgb) => Math.hypot(...a.map((v, i) => v - b[i]!));

/** CSS variables for a theme. See @theme in styles.css for what each is for. */
export function palette(theme: DesktopTheme): Record<string, string> {
  const base = parse(theme.background);
  const light = luminance(base) > 0.35;
  const ink = readable(parse(theme.foreground), base, 7);
  const lamp = readable(parse(theme.accent), base, 3.2);
  const step = (amount: number) => mix(base, ink, amount);

  // Red means trouble, but not in a theme whose tunnel color is red.
  const [accentHue, colorful] = hue(lamp);
  const redAccent = colorful > 0.35 && (accentHue < 25 || accentHue > 335);
  const signal = parse(redAccent ? (light ? "#8a5a00" : "#ffb224") : light ? "#c22f22" : "#ff5b4d");
  // Direct traffic has the text's color. Where that's also the accent, it
  // steps back so the two routes still look different.
  const track = distance(lamp, ink) < 90 ? step(0.5) : mix(ink, base, 0.12);

  const colors: Record<string, Rgb> = {
    enamel: base,
    sunk: mix(base, BLACK, light ? 0.04 : 0.25),
    plate: light ? mix(base, WHITE, 0.45) : step(0.045),
    "plate-2": step(light ? 0.05 : 0.08),
    "plate-3": step(light ? 0.09 : 0.12),
    rule: step(0.15),
    "rule-2": step(0.23),
    ink,
    "ink-2": readable(step(0.72), base, 4.5),
    "ink-3": readable(step(0.52), base, 3.6),
    "ink-4": step(0.38),
    lamp,
    "lamp-2": mix(lamp, light ? BLACK : WHITE, 0.25),
    "lamp-deep": mix(base, lamp, 0.2),
    "on-lamp": contrast(WHITE, lamp) > contrast(mix(BLACK, base, 0.3), lamp) ? WHITE : mix(BLACK, light ? BLACK : base, 0.3),
    track,
    signal,
    "signal-2": readable(mix(signal, light ? BLACK : WHITE, light ? 0.25 : 0.6), base, 4.5),
    "signal-deep": mix(base, signal, light ? 0.12 : 0.18),
    go: parse(light ? "#1b8a5a" : "#6fd3a5"),
  };
  return {
    ...Object.fromEntries(Object.entries(colors).map(([name, rgb]) => [`--color-${name}`, format(rgb)])),
    "--color-shade": light ? "rgb(0 0 0 / 0.28)" : "rgb(0 0 0 / 0.8)",
    "color-scheme": light ? "light" : "dark",
  };
}

let applied: string[] = [];

/** Applies a theme, or goes back to Splitwire's own colors. */
export function applyTheme(theme: DesktopTheme | null) {
  const root = document.documentElement.style;
  for (const name of applied) root.removeProperty(name);
  const variables = theme ? palette(theme) : {};
  for (const [name, value] of Object.entries(variables)) root.setProperty(name, value);
  applied = Object.keys(variables);
}
