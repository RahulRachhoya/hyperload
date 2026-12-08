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

/** Each network link keeps one colour everywhere in the app. */
const LINK_COLORS = ["#4f8cff", "#22c55e", "#f59e0b", "#e879f9", "#06b6d4", "#f97316"];
const linkSlots = new Map<string, number>();
export function linkColor(id: string | null | undefined): string {
  const key = id ?? "";
  if (!linkSlots.has(key)) linkSlots.set(key, linkSlots.size);
  return LINK_COLORS[linkSlots.get(key)! % LINK_COLORS.length];
}

const KINDS: [RegExp, string, string][] = [
  [/\.(mp4|mkv|avi|mov|webm|wmv|flv|m4v)$/i, "video", "#a855f7"],
  [/\.(mp3|flac|wav|aac|ogg|m4a|opus)$/i, "audio", "#22c55e"],
  [/\.(zip|rar|7z|tar|gz|bz2|xz|zst|tgz)$/i, "archive", "#f59e0b"],
  [/\.(exe|msi|msix|appx|dmg|pkg|deb|rpm|apk)$/i, "app", "#64748b"],
  [/\.(iso|img|vhdx?)$/i, "disk", "#0ea5e9"],
  [/\.(pdf|docx?|xlsx?|pptx?|txt|epub|csv)$/i, "doc", "#ef4444"],
  [/\.(png|jpe?g|gif|webp|svg|bmp|heic)$/i, "image", "#06b6d4"],
];

export function fileKind(name: string): { kind: string; color: string; ext: string } {
  const ext = (name.match(/\.([a-z0-9]{1,5})$/i)?.[1] ?? "").toUpperCase();
  const hit = KINDS.find(([re]) => re.test(name));
  return { kind: hit?.[1] ?? "file", color: hit?.[2] ?? "#475569", ext: ext || "FILE" };
}

/** Show host and path only: query strings often carry signed tokens. */
export function shortUrl(url: string): string {
  try {
    const u = new URL(url);
    return u.host + u.pathname;
  } catch {
    return url;
  }
}

export const looksLikeUrl = (s: string) => /^https?:\/\/\S+$/i.test(s.trim());
