import { useEffect, useMemo, useRef, useState } from "react";
import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, type Download, type PathStat, type Segment } from "./api";
import { Icon, IconButton, Sparkline, StatusPill } from "./ui";
import { bytes, eta, fileExt, linkColor, shortUrl, speed } from "./util";

export interface Live {
  downloaded: number;
  total: number | null;
  speed: number;
  paths: PathStat[];
}

type Filter = "all" | "active" | "completed" | "failed";
const FILTERS: [Filter, string][] = [["all", "All"], ["active", "Active"], ["completed", "Completed"], ["failed", "Failed"]];
const isActive = (d: Download) => d.status === "downloading" || d.status === "queued" || d.status === "paused";

export function SpeedPanel(props: { total: number; history: number[]; links: PathStat[]; counts: Record<string, number> }) {
  return (
    <section className="panel speed-panel">
      <div className="speed-now">
        <span className="label">Total speed</span>
        <span className="big">{speed(props.total)}</span>
        <div className="link-chips">
          {props.links.length === 0 && <span className="muted">Idle</span>}
          {props.links.map((l) => (
            <span key={l.id} className="chip">
              <i style={{ background: linkColor(l.id) }} />
              {l.name}
              <b>{speed(l.speed_bps)}</b>
            </span>
          ))}
        </div>
      </div>
      <Sparkline samples={props.history} format={speed} />
      <div className="speed-stats">
        <div><b>{props.counts.downloading ?? 0}</b><span>Downloading</span></div>
        <div><b>{props.counts.queued ?? 0}</b><span>Queued</span></div>
        <div><b>{props.counts.completed ?? 0}</b><span>Completed</span></div>
      </div>
    </section>
  );
}

const MAX_BARS = 240;

/** Pieces placed by byte offset, filled by progress, coloured by the link that fetched them.
 *  Huge files have tens of thousands of pieces, so neighbours merge into at most MAX_BARS bars. */
function SegmentMap({ segments, size }: { segments: Segment[]; size: number }) {
  const bars: { start: number; len: number; done: number; link: string }[] = [];
  const per = Math.ceil(segments.length / MAX_BARS);
  for (let i = 0; i < segments.length; i += per) {
    const group = segments.slice(i, i + per);
    const start = group[0].start;
    const last = group[group.length - 1];
    const end = last.end ?? size - 1;
    const busiest = group.reduce((m, s) => (s.done > m.done ? s : m), group[0]);
    bars.push({ start, len: end - start + 1, done: group.reduce((n, s) => n + s.done, 0), link: busiest.interface ?? "" });
  }
  return (
    <div className="segmap" aria-label="Download pieces">
      {bars.map((b) => (
        <div key={b.start} className="seg" style={{ left: `${(b.start / size) * 100}%`, width: `${(b.len / size) * 100}%` }}>
          <div className="seg-fill" style={{ width: `${Math.min(100, (b.done / b.len) * 100)}%`, background: linkColor(b.link) }} />
        </div>
      ))}
    </div>
  );
}

function Details({ d, live, onToast }: { d: Download; live?: Live; onToast: (m: string) => void }) {
  const [segments, setSegments] = useState<Segment[]>([]);
  const [names, setNames] = useState<Record<string, string>>({});
  useEffect(() => {
    api.interfaces().then((ifs) => setNames(Object.fromEntries(ifs.map((i) => [i.id, i.name])))).catch(() => {});
  }, []);
  useEffect(() => {
    let alive = true;
    const load = () => api.segments(d.id).then((s) => alive && setSegments(s)).catch(() => {});
    load();
    const t = d.status === "downloading" ? setInterval(load, 1000) : undefined;
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [d.id, d.status]);

  const used = [...new Set(segments.map((s) => s.interface ?? ""))];
  return (
    <div className="details" onClick={(e) => e.stopPropagation()}>
      {d.size ? <SegmentMap segments={segments} size={d.size} /> : null}
      <div className="details-grid">
        <span>Source</span>
        <span className="mono" title="Query string hidden">{shortUrl(d.url)}</span>
        <span>Saved to</span>
        <span className="mono">{d.final_path ?? d.dest_dir}</span>
        <span>Mode</span>
        <span>{d.ranges ? `Parallel · ${segments.length} pieces` : "Single connection (server does not support ranges)"}</span>
        {live && live.paths.length > 0 && (
          <>
            <span>Links</span>
            <span className="link-chips">
              {live.paths.map((p) => (
                <span key={p.id} className="chip">
                  <i style={{ background: linkColor(p.id) }} />
                  {p.name} · {p.connections} conn <b>{speed(p.speed_bps)}</b>
                </span>
              ))}
            </span>
          </>
        )}
        {!live && used.length > 1 && (
          <>
            <span>Links</span>
            <span className="link-chips">
              {used.map((u) => (
                <span key={u} className="chip"><i style={{ background: linkColor(u) }} />{u ? names[u] ?? "Network link" : "Default route"}</span>
              ))}
            </span>
          </>
        )}
        {d.error && (
          <>
            <span>Error</span>
            <span className="error-text">{d.error}</span>
          </>
        )}
      </div>
      {d.status === "completed" && d.final_path && (
        <div className="details-actions">
          <button
            className="btn ghost danger"
            onClick={() => api.remove(d.id, true).then(() => onToast("File deleted")).catch((e) => onToast(String(e)))}
          >
            <Icon name="trash" size={15} /> Delete file
          </button>
        </div>
      )}
    </div>
  );
}

function DownloadCard({ d, live, onToast }: { d: Download; live?: Live; onToast: (m: string) => void }) {
  const [open, setOpen] = useState(false);
  const ext = fileExt(d.filename);
  const done = live?.downloaded ?? d.downloaded;
  const total = live?.total ?? d.size;
  const pct = total ? Math.min(100, (done / total) * 100) : d.status === "completed" ? 100 : 0;
  const running = d.status === "downloading";
  const act = (p: Promise<unknown>) => p.catch((e) => onToast(String(e)));

  let meta: string;
  switch (d.status) {
    case "downloading":
      meta = [`${bytes(done)} of ${bytes(total)}`, live ? speed(live.speed) : "Starting…", total && live ? eta(total - done, live.speed) : ""].filter(Boolean).join("  ·  ");
      break;
    case "completed":
      meta = bytes(total ?? done);
      break;
    case "failed":
      meta = d.error ?? "Failed";
      break;
    default:
      meta = total ? `${bytes(done)} of ${bytes(total)}` : bytes(done);
  }

  return (
    <article className={`card ${open ? "open" : ""} status-${d.status}`} onClick={() => setOpen(!open)}>
      <div className="card-row">
        <div className="file-badge">{ext.slice(0, 4)}</div>
        <div className="card-main">
          <div className="title-row">
            <span className="name" title={d.filename}>{d.filename}</span>
            <StatusPill status={d.status} />
          </div>
          <div className={`meta ${d.status === "failed" ? "error-text" : ""}`}>{meta}</div>
          {d.status !== "completed" && (
            <div className="bar">
              <div className={`bar-fill bar-${d.status}`} style={{ width: `${pct}%` }} />
            </div>
          )}
        </div>
        <div className="actions">
          {(running || d.status === "queued") && <IconButton icon="pause" label="Pause" onClick={() => act(api.pause(d.id))} />}
          {d.status === "paused" && <IconButton icon="play" label="Resume" tone="accent" onClick={() => act(api.resume(d.id))} />}
          {d.status === "failed" && <IconButton icon="retry" label="Retry" tone="accent" onClick={() => act(api.resume(d.id))} />}
          {d.status === "completed" && d.final_path && (
            <>
              <IconButton icon="open" label="Open file" onClick={() => act(openPath(d.final_path!))} />
              <IconButton icon="folder" label="Show in folder" onClick={() => act(revealItemInDir(d.final_path!))} />
            </>
          )}
          {isActive(d) ? (
            <IconButton icon="x" label="Cancel" tone="danger" onClick={() => act(api.cancel(d.id))} />
          ) : (
            <IconButton icon="trash" label="Remove from list" onClick={() => act(api.remove(d.id, false))} />
          )}
        </div>
      </div>
      {open && <Details d={d} live={live} onToast={onToast} />}
    </article>
  );
}

export function DownloadsPage(props: {
  downloads: Download[];
  live: Record<number, Live>;
  onAdd: () => void;
  onToast: (m: string) => void;
}) {
  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");
  const shown = useMemo(
    () =>
      props.downloads.filter((d) => {
        const f =
          filter === "all" ||
          (filter === "active" && isActive(d)) ||
          (filter === "completed" && d.status === "completed") ||
          (filter === "failed" && (d.status === "failed" || d.status === "cancelled"));
        return f && d.filename.toLowerCase().includes(query.toLowerCase());
      }),
    [props.downloads, filter, query],
  );

  return (
    <>
      <div className="toolbar">
        <div className="tabs" role="tablist">
          {FILTERS.map(([key, label]) => (
            <button key={key} role="tab" aria-selected={filter === key} className={filter === key ? "on" : ""} onClick={() => setFilter(key)}>
              {label}
            </button>
          ))}
        </div>
        <label className="search">
          <Icon name="search" size={15} />
          <input placeholder="Search downloads" value={query} onChange={(e) => setQuery(e.target.value)} />
        </label>
      </div>
      {shown.length === 0 ? (
        <div className="empty">
          <div className="empty-icon"><Icon name="download" size={34} /></div>
          <h3>{props.downloads.length ? "Nothing here" : "No downloads yet"}</h3>
          <p>Paste a link with <kbd>Ctrl</kbd>+<kbd>V</kbd>, click <b>New download</b>, or just click a download link in your browser.</p>
          <button className="btn primary" onClick={props.onAdd}><Icon name="plus" size={16} /> New download</button>
        </div>
      ) : (
        <div className="list">
          {shown.map((d) => (
            <DownloadCard key={d.id} d={d} live={d.status === "downloading" ? props.live[d.id] : undefined} onToast={props.onToast} />
          ))}
        </div>
      )}
    </>
  );
}

export function AddDialog(props: { initialUrl: string; defaultDir: string; onClose: () => void; onToast: (m: string) => void }) {
  const [url, setUrl] = useState(props.initialUrl);
  const [dir, setDir] = useState(props.defaultDir);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus(), []);

  const submit = async () => {
    setBusy(true);
    setError("");
    try {
      await api.add(url, dir);
      props.onToast("Download started");
      props.onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="overlay" onMouseDown={props.onClose}>
      <form
        className="dialog"
        onMouseDown={(e) => e.stopPropagation()}
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy) submit();
        }}
        onKeyDown={(e) => e.key === "Escape" && props.onClose()}
      >
        <h2>New download</h2>
        <label className="field">
          <span>Link</span>
          <input ref={input} value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://example.com/file.zip" spellCheck={false} />
        </label>
        <label className="field">
          <span>Save to</span>
          <div className="field-row">
            <input value={dir} onChange={(e) => setDir(e.target.value)} spellCheck={false} />
            <button
              type="button"
              className="btn ghost"
              onClick={async () => {
                const picked = await pickFolder({ directory: true, defaultPath: dir });
                if (typeof picked === "string") setDir(picked);
              }}
            >
              <Icon name="folder" size={15} /> Browse
            </button>
          </div>
        </label>
        {error && <p className="form-error"><Icon name="alert" size={15} /> {error}</p>}
        <div className="dialog-actions">
          <button type="button" className="btn ghost" onClick={props.onClose}>Cancel</button>
          <button type="submit" className="btn primary" disabled={busy || !url.trim()}>
            <Icon name="download" size={16} /> {busy ? "Checking link…" : "Download"}
          </button>
        </div>
      </form>
    </div>
  );
}
