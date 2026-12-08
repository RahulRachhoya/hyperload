import { useEffect, useState } from "react";
import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { openPath } from "@tauri-apps/plugin-opener";
import { api, type Integration, type Settings } from "./api";
import { Icon, Toggle } from "./ui";

const STORE_PAGES: [string, string][] = [
  ["Chrome / Brave / Vivaldi / Opera", "chrome://extensions"],
  ["Edge", "edge://extensions"],
  ["Firefox", "about:debugging#/runtime/this-firefox"],
];

export function SettingsPage({ settings, onSaved, onToast }: { settings: Settings; onSaved: (s: Settings) => void; onToast: (m: string) => void }) {
  const [integration, setIntegration] = useState<Integration | null>(null);
  const refresh = () => api.integration().then(setIntegration).catch(() => {});
  useEffect(() => void refresh(), []);

  const save = async (patch: Partial<Settings>) => {
    try {
      onSaved(await api.saveSettings({ ...settings, ...patch }));
      if ("browserIntegration" in patch) refresh();
    } catch (e) {
      onToast(String(e));
    }
  };

  const copy = (text: string) => navigator.clipboard.writeText(text).then(() => onToast("Copied"));

  return (
    <>
      <div className="page-head"><div><h2>Settings</h2></div></div>

      <section className="panel">
        <h3>Downloads</h3>
        <div className="setting">
          <div><b>Save files to</b><span className="muted mono">{settings.downloadDir}</span></div>
          <div className="setting-actions">
            <button className="btn ghost" onClick={() => openPath(settings.downloadDir).catch((e) => onToast(String(e)))}><Icon name="open" size={15} /> Open</button>
            <button
              className="btn ghost"
              onClick={async () => {
                const dir = await pickFolder({ directory: true, defaultPath: settings.downloadDir });
                if (typeof dir === "string") save({ downloadDir: dir });
              }}
            >
              <Icon name="folder" size={15} /> Change
            </button>
          </div>
        </div>
        <div className="setting">
          <div><b>Connections per download</b><span className="muted">More connections help on fast or distant servers. Some servers limit this.</span></div>
          <div className="stepper">
            <input type="range" min={1} max={16} value={settings.workers} onChange={(e) => save({ workers: Number(e.target.value) })} />
            <b>{settings.workers}</b>
          </div>
        </div>
        <div className="setting">
          <div><b>Downloads at the same time</b><span className="muted">Extra downloads wait in the queue and start automatically.</span></div>
          <div className="stepper">
            <input type="range" min={1} max={10} value={settings.maxActive} onChange={(e) => save({ maxActive: Number(e.target.value) })} />
            <b>{settings.maxActive}</b>
          </div>
        </div>
      </section>

      <section className="panel">
        <h3>Browser integration</h3>
        <div className="setting">
          <div><b>Catch downloads from browsers</b><span className="muted">When you click a download link, the browser hands it to HyperLoad.</span></div>
          <Toggle checked={settings.browserIntegration} label="Browser integration" onChange={(v) => save({ browserIntegration: v })} />
        </div>
        <div className="setting">
          <div><b>Show HyperLoad when a browser download arrives</b></div>
          <Toggle checked={settings.showOnBrowserDownload} label="Show window on browser download" onChange={(v) => save({ showOnBrowserDownload: v })} />
        </div>
        {integration && (
          <>
            <div className="browser-grid">
              {integration.browsers.map((b) => (
                <span key={b.browser} className={`browser ${b.registered ? "ok" : ""}`}>
                  <Icon name={b.registered ? "check" : "x"} size={14} /> {b.browser}
                </span>
              ))}
              <span className="browser ok" title="Opera uses the Chrome registration"><Icon name="check" size={14} /> Opera</span>
            </div>
            <div className="install">
              <div className="install-head"><Icon name="puzzle" size={18} /> <b>Add the HyperLoad extension to your browser (one time)</b></div>
              <ol>
                <li>Open your browser’s extensions page:
                  <span className="link-chips">
                    {STORE_PAGES.map(([name, url]) => (
                      <button key={name} className="chip clickable" onClick={() => copy(url)} title="Copy address">{name}: <span className="mono">{url}</span> <Icon name="copy" size={12} /></button>
                    ))}
                  </span>
                </li>
                <li>Chromium browsers: turn on <b>Developer mode</b>, click <b>Load unpacked</b>, pick the folder below.<br />Firefox: click <b>Load Temporary Add-on</b> and pick <span className="mono">manifest.json</span> in that folder.</li>
                <li>
                  <div className="field-row">
                    <span className="mono path">{integration.extensionDir}</span>
                    <button className="btn ghost" onClick={() => copy(integration.extensionDir)}><Icon name="copy" size={15} /> Copy</button>
                    <button className="btn ghost" onClick={() => openPath(integration.extensionDir).catch((e) => onToast(String(e)))}><Icon name="folder" size={15} /> Open</button>
                  </div>
                </li>
              </ol>
              <p className="muted">Without the extension you can still paste links here with <kbd>Ctrl</kbd>+<kbd>V</kbd>. Safari is not supported.</p>
            </div>
          </>
        )}
      </section>
    </>
  );
}
