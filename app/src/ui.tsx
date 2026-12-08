import { useState, type ReactNode } from "react";
import type { Status } from "./api";

const PATHS: Record<string, ReactNode> = {
  download: <><path d="M12 3v12" /><path d="m7 10 5 5 5-5" /><path d="M5 21h14" /></>,
  network: <><rect x="9" y="2" width="6" height="6" rx="1" /><rect x="2" y="16" width="6" height="6" rx="1" /><rect x="16" y="16" width="6" height="6" rx="1" /><path d="M5 16v-3h14v3M12 8v5" /></>,
  settings: <><circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z" /></>,
  plus: <><path d="M12 5v14M5 12h14" /></>,
  pause: <><rect x="6" y="5" width="4" height="14" rx="1" /><rect x="14" y="5" width="4" height="14" rx="1" /></>,
  play: <><path d="M7 4.5v15l13-7.5z" /></>,
  x: <><path d="M18 6 6 18M6 6l12 12" /></>,
  folder: <><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></>,
  open: <><path d="M14 4h6v6" /><path d="M20 4 10 14" /><path d="M19 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1h5" /></>,
  trash: <><path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3" /></>,
  retry: <><path d="M3 12a9 9 0 0 1 15.5-6.2L21 8" /><path d="M21 3v5h-5" /><path d="M21 12a9 9 0 0 1-15.5 6.2L3 16" /><path d="M3 21v-5h5" /></>,
  search: <><circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" /></>,
  wifi: <><path d="M5 12.5a10 10 0 0 1 14 0" /><path d="M8.5 16a5 5 0 0 1 7 0" /><path d="M2 9a15 15 0 0 1 20 0" /><circle cx="12" cy="19.5" r="1" /></>,
  ethernet: <><rect x="4" y="6" width="16" height="12" rx="2" /><path d="M8 18v-4M12 18v-4M16 18v-4M9 6V4h6v2" /></>,
  cellular: <><path d="M4 20v-3M9 20v-7M14 20V9M19 20V4" /></>,
  other: <><circle cx="12" cy="12" r="9" /><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18" /></>,
  copy: <><rect x="9" y="9" width="11" height="11" rx="2" /><path d="M5 15V5a1 1 0 0 1 1-1h9" /></>,
  puzzle: <><path d="M10 3h4v3a2 2 0 1 0 4 0V3h3v7h-3a2 2 0 1 0 0 4h3v7h-7v-3a2 2 0 1 0-4 0v3H3v-7h3a2 2 0 1 0 0-4H3V3h7z" /></>,
  check: <><path d="m5 12 5 5 9-10" /></>,
  alert: <><path d="M12 8v5M12 16.5v.5" /><path d="M10.3 3.9 2.4 18a2 2 0 0 0 1.7 3h15.8a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" /></>,
  bolt: <><path d="M13 2 4 14h7l-1 8 9-12h-7z" /></>,
  sun: <><circle cx="12" cy="12" r="4" /><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" /></>,
  moon: <><path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z" /></>,
  monitor: <><rect x="3" y="4" width="18" height="12" rx="2" /><path d="M8 20h8M12 16v4" /></>,
  store: <><path d="M4 9h16l-1 11H5z" /><path d="M9 9V7a3 3 0 0 1 6 0v2" /></>,
};

export function Icon({ name, size = 18 }: { name: keyof typeof PATHS | string; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {PATHS[name] ?? PATHS.other}
    </svg>
  );
}

export function IconButton(props: { icon: string; label: string; onClick: () => void; tone?: "danger" | "accent" }) {
  return (
    <button className={`icon-btn ${props.tone ?? ""}`} title={props.label} aria-label={props.label} onClick={(e) => { e.stopPropagation(); props.onClick(); }}>
      <Icon name={props.icon} size={16} />
    </button>
  );
}

export function Toggle(props: { checked: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <label className="toggle" title={props.label}>
      <input type="checkbox" checked={props.checked} aria-label={props.label} onChange={(e) => props.onChange(e.target.checked)} />
      <span />
    </label>
  );
}

const STATUS_LABEL: Record<Status, string> = {
  queued: "Queued",
  downloading: "Downloading",
  paused: "Paused",
  completed: "Completed",
  failed: "Failed",
  cancelled: "Cancelled",
};

export const StatusPill = ({ status }: { status: Status }) => <span className={`pill pill-${status}`}>{STATUS_LABEL[status]}</span>;

/** Total speed over the last samples (one per second, newest right). Hover shows the value at that moment. */
export function Sparkline({ samples, format, height = 90 }: { samples: number[]; format: (v: number) => string; height?: number }) {
  const [hover, setHover] = useState<number | null>(null);
  const w = 600;
  const max = Math.max(...samples, 1);
  const x = (i: number) => (i / Math.max(samples.length - 1, 1)) * w;
  const y = (v: number) => height - 1 - (v / max) * (height - 8);
  const line = samples.map((v, i) => `${i ? "L" : "M"}${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(" ");
  const ago = hover === null ? 0 : samples.length - 1 - hover;
  return (
    <div
      className="speed-graph"
      onMouseMove={(e) => {
        const r = e.currentTarget.getBoundingClientRect();
        setHover(Math.round(((e.clientX - r.left) / r.width) * (samples.length - 1)));
      }}
      onMouseLeave={() => setHover(null)}
    >
      <svg className="spark" viewBox={`0 0 ${w} ${height}`} preserveAspectRatio="none" role="img" aria-label="Total speed, last 90 seconds">
        <path className="area" d={`${line} L${w},${height} L0,${height} Z`} />
        <line className="base" x1="0" x2={w} y1={height - 0.5} y2={height - 0.5} vectorEffect="non-scaling-stroke" />
        <path className="line" d={line} vectorEffect="non-scaling-stroke" strokeLinejoin="round" />
        {hover !== null && <line className="cross" x1={x(hover)} x2={x(hover)} y1="0" y2={height} vectorEffect="non-scaling-stroke" />}
      </svg>
      {hover !== null && (
        <span className="spark-tip" style={{ left: `${(hover / Math.max(samples.length - 1, 1)) * 100}%` }}>
          {format(samples[hover])} · {ago ? `${ago}s ago` : "now"}
        </span>
      )}
    </div>
  );
}
