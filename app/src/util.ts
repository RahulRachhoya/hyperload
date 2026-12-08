const UNITS = ["B", "KB", "MB", "GB", "TB"];

export function bytes(n: number | null | undefined): string {
  if (n == null) return "—";
  let v = n;
  let u = 0;
  while (v >= 1024 && u < UNITS.length - 1) {
    v /= 1024;
    u++;
  }
  return `${v.toFixed(v >= 100 || u === 0 ? 0 : 1)} ${UNITS[u]}`;
}

export const speed = (bps: number) => `${bytes(bps)}/s`;

export function eta(left: number, bps: number): string {
  if (bps < 1 || left <= 0) return "";
  const s = Math.round(left / bps);
  if (s < 60) return `${s}s left`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s left`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m left`;
}

/** Each network link keeps one colour for the session: validated slots, assigned in order, never cycled. */
const SLOTS = 4;
const linkSlots = new Map<string, number>();
export function linkColor(id: string | null | undefined): string {
  const key = id ?? "";
  if (!linkSlots.has(key)) linkSlots.set(key, linkSlots.size);
  const slot = linkSlots.get(key)!;
  // ponytail: a 5th simultaneous link shares a neutral; links are always named next to the colour.
  return slot < SLOTS ? `var(--s${slot + 1})` : "var(--muted)";
}

export const fileExt = (name: string) => (name.match(/\.([a-z0-9]{1,5})$/i)?.[1] ?? "file").toUpperCase();

/** Show host and path only: query strings often carry signed tokens. */
export function shortUrl(url: string): string {
  try {
    const u = new URL(url);
    return u.host + u.pathname;
  } catch {
    return url;
  }
}

import { getCurrentWindow } from "@tauri-apps/api/window";
import type { Theme } from "./api";

const darkQuery = matchMedia("(prefers-color-scheme: dark)");
let chosen: Theme = (localStorage.getItem("theme") as Theme) ?? "system";
const paint = () => {
  document.documentElement.dataset.theme = chosen === "system" ? (darkQuery.matches ? "dark" : "light") : chosen;
};
darkQuery.addEventListener("change", paint);

/** Apply a theme to the page and the window frame; remembered so the next start paints right away. */
export function applyTheme(theme: Theme) {
  chosen = theme;
  localStorage.setItem("theme", theme);
  paint();
  getCurrentWindow().setTheme(theme === "system" ? null : theme).catch(() => {});
}
paint();

export const looksLikeUrl = (s: string) => /^https?:\/\/\S+$/i.test(s.trim());
