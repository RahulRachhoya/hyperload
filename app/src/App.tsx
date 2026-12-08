import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type Download, type EngineEvent, type PathStat, type Settings } from "./api";
import { ConnectBanner } from "./Browsers";
import { AddDialog, DownloadsPage, SpeedPanel, type Live } from "./Downloads";
import { NetworkPage } from "./Network";
import { SettingsPage } from "./Settings";
import { Icon } from "./ui";
import { applyTheme, looksLikeUrl, speed } from "./util";

type Page = "downloads" | "network" | "settings";
const HISTORY = 90; // seconds of speed graph

export default function App() {
  const [page, setPage] = useState<Page>("downloads");
  const [downloads, setDownloads] = useState<Download[]>([]);
  const [live, setLive] = useState<Record<number, Live>>({});
  const [history, setHistory] = useState<number[]>(() => Array(HISTORY).fill(0));
  const [settings, setSettings] = useState<Settings | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimer = useRef<number>(undefined);

  const showToast = useCallback((m: string) => {
    setToast(m);
    clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 3500);
  }, []);

  const refresh = useCallback(() => api.list().then(setDownloads).catch((e) => showToast(String(e))), [showToast]);

  useEffect(() => {
    refresh();
    api.settings().then((s) => {
      setSettings(s);
      applyTheme(s.theme);
    });
    const offEngine = listen<EngineEvent>("engine", ({ payload: e }) => {
      if (e.type === "progress") {
        setLive((l) => ({ ...l, [e.id]: { downloaded: e.downloaded, total: e.total, speed: e.speed_bps, paths: e.paths } }));
      } else {
        if (e.status !== "downloading") setLive(({ [e.id]: _, ...rest }) => rest);
        refresh();
      }
    });
    const offToast = listen<string>("toast", ({ payload }) => {
      showToast(payload);
      refresh();
    });
    return () => {
      offEngine.then((f) => f());
      offToast.then((f) => f());
    };
  }, [refresh, showToast]);

  const active = downloads.filter((d) => d.status === "downloading");
  const total = active.reduce((s, d) => s + (live[d.id]?.speed ?? 0), 0);

  // One graph sample per second.
  const totalRef = useRef(0);
  totalRef.current = total;
  useEffect(() => {
    const t = setInterval(() => setHistory((h) => [...h.slice(1), totalRef.current]), 1000);
    return () => clearInterval(t);
  }, []);

  // Per-link speed summed over all running downloads.
  const links = useMemo(() => {
    const by = new Map<string, PathStat>();
    for (const d of active) {
      for (const p of live[d.id]?.paths ?? []) {
        const cur = by.get(p.id);
        by.set(p.id, cur ? { ...cur, connections: cur.connections + p.connections, bytes: cur.bytes + p.bytes, speed_bps: cur.speed_bps + p.speed_bps } : p);
      }
    }
    return [...by.values()];
  }, [active, live]);

  const counts = useMemo(() => downloads.reduce<Record<string, number>>((c, d) => ({ ...c, [d.status]: (c[d.status] ?? 0) + 1 }), {}), [downloads]);

  // Ctrl+V anywhere (outside text fields) with a link on the clipboard opens the add dialog.
  useEffect(() => {
    const onPaste = (e: ClipboardEvent) => {
      const target = e.target as HTMLElement;
      if (adding !== null || target.closest("input, textarea")) return;
      const text = e.clipboardData?.getData("text") ?? "";
      if (looksLikeUrl(text)) {
        setAdding(text.trim());
        setPage("downloads");
      }
    };
    window.addEventListener("paste", onPaste);
    return () => window.removeEventListener("paste", onPaste);
  }, [adding]);

  const nav: [Page, string, string][] = [
    ["downloads", "Downloads", "download"],
    ["network", "Network", "network"],
    ["settings", "Settings", "settings"],
  ];

  return (
    <div className="shell">
      <aside className="sidebar">
        <div className="brand">
          <img src="/logo.svg" alt="" />
          <span>HyperLoad</span>
        </div>
        <button className="btn primary new" onClick={() => setAdding("")}>
          <Icon name="plus" size={17} /> New download
        </button>
        <nav>
          {nav.map(([key, label, icon]) => (
            <button key={key} className={page === key ? "on" : ""} onClick={() => setPage(key)}>
              <Icon name={icon} />
              {label}
              {key === "downloads" && active.length > 0 && <span className="count">{active.length}</span>}
            </button>
          ))}
        </nav>
        <div className="sidebar-foot">
          <span className={`dot ${total > 0 ? "on" : ""}`} />
          {total > 0 ? speed(total) : "Ready"}
        </div>
      </aside>

      <main className="content">
        {page === "downloads" && (
          <>
            <ConnectBanner onToast={showToast} />
            <SpeedPanel total={total} history={history} links={links} counts={counts} />
            <DownloadsPage downloads={downloads} live={live} onAdd={() => setAdding("")} onToast={showToast} />
          </>
        )}
        {page === "network" && <NetworkPage links={links} onToast={showToast} />}
        {page === "settings" && settings && (
          <SettingsPage
            settings={settings}
            onSaved={(s) => {
              setSettings(s);
              applyTheme(s.theme);
            }}
            onToast={showToast}
          />
        )}
      </main>

      {adding !== null && settings && (
        <AddDialog
          initialUrl={adding}
          defaultDir={settings.downloadDir}
          onClose={() => {
            setAdding(null);
            refresh();
          }}
          onToast={showToast}
        />
      )}
      {toast && <div className="toast" role="status">{toast}</div>}
    </div>
  );
}
