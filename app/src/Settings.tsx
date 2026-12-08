import { useEffect, useState } from "react";
import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
import { api, type Integration, type Settings, type Theme } from "./api";
import { RELEASES, STORES } from "./links";
import { Icon, Toggle } from "./ui";

const THEMES: [Theme, string, string][] = [["system", "System", "monitor"], ["light", "Light", "sun"], ["dark", "Dark", "moon"]];

export function SettingsPage({ settings, onSaved, onToast }: { settings: Settings; onSaved: (s: Settings) => void; onToast: (m: string) => void }) {
  const [integration, setIntegration] = useState<Integration | null>(null);
  const refresh = () => api.integration().then(setIntegration).catch(() => {});
  useEffect(() => void refresh(), []);

  const save = async (patch: Partial<Settings>) => {
    onSaved({ ...settings, ...patch }); // feel instant; the reply below has the final values
    try {
      onSaved(await api.saveSettings({ ...settings, ...patch }));
      if ("browserIntegration" in patch) refresh();
    } catch (e) {
      onToast(String(e));
    }
  };

  const copy = (text: string) => navigator.clipboard.writeText(text).then(() => onToast("Copied"));
  const stores = STORES.filter((s) => s.url);

  return (
    <>
      <div className="page-head"><h2>Settings</h2></div>

      <section className="panel settings">
        <h3>Appearance</h3>
        <div className="setting">
          <div><b>Theme</b><span className="muted">System follows your Windows light or dark setting.</span></div>
          <div className="segmented" role="radiogroup" aria-label="Theme">
            {THEMES.map(([value, label, icon]) => (
              <button key={value} role="radio" aria-checked={settings.theme === value} className={settings.theme === value ? "on" : ""} onClick={() => save({ theme: value })}>
                <Icon name={icon} size={15} /> {label}
              </button>
            ))}
          </div>
        </div>
      </section>

      <section className="panel settings">
        <h3>Downloads</h3>
        <div className="setting">
          <div><b>Save files to</b><span className="muted mono">{settings.downloadDir}</span></div>
          <div className="setting-actions">
            <button className="btn" onClick={() => openPath(settings.downloadDir).catch((e) => onToast(String(e)))}><Icon name="open" size={15} /> Open</button>
            <button
              className="btn"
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
            <input type="range" min={1} max={16} value={settings.workers} aria-label="Connections per download" onChange={(e) => save({ workers: Number(e.target.value) })} />
            <b>{settings.workers}</b>
          </div>
        </div>
        <div className="setting">
          <div><b>Downloads at the same time</b><span className="muted">Extra downloads wait in the queue and start automatically.</span></div>
          <div className="stepper">
            <input type="range" min={1} max={10} value={settings.maxActive} aria-label="Downloads at the same time" onChange={(e) => save({ maxActive: Number(e.target.value) })} />
            <b>{settings.maxActive}</b>
          </div>
        </div>
      </section>

      <section className="panel settings">
        <h3>Browser integration</h3>
        <div className="setting">
          <div><b>Catch downloads from browsers</b><span className="muted">When you click a download link, the browser hands it to HyperLoad.</span></div>
          <Toggle checked={settings.browserIntegration} label="Browser integration" onChange={(v) => save({ browserIntegration: v })} />
        </div>
        <div className="setting">
          <div><b>Show HyperLoad when a browser download arrives</b></div>
          <Toggle checked={settings.showOnBrowserDownload} label="Show window on browser download" onChange={(v) => save({ showOnBrowserDownload: v })} />
        </div>
        <div className="setting">
          <div>
            <b>Get the browser extension</b>
            <span className="muted">Install it once in each browser you use. It works in Chrome, Edge, Firefox, Brave, Opera and Vivaldi.</span>
          </div>
          {stores.length > 0 && (
            <div className="store-row">
              {stores.map((s) => (
                <button key={s.browser} className="btn" title={s.note} onClick={() => openUrl(s.url).catch((e) => onToast(String(e)))}>
                  <Icon name="store" size={15} /> {s.browser}
                </button>
              ))}
            </div>
          )}
        </div>
        {integration && (
          <>
            <div className="browser-grid" aria-label="Browsers this app is registered with">
              {integration.browsers.map((b) => (
                <span key={b.browser} className={`browser ${b.registered ? "ok" : ""}`}>
                  <Icon name={b.registered ? "check" : "x"} size={13} /> {b.browser}
                </span>
              ))}
            </div>
            <details className="manual" open={stores.length === 0}>
              <summary>Install the extension manually</summary>
              <ol>
                <li>
                  Download <b>hyperload-extension.zip</b> from the{" "}
                  <a href="#" onClick={(e) => { e.preventDefault(); openUrl(RELEASES); }}>latest release</a> and unzip it, or use the folder below.
                </li>
                <li>Chrome, Edge, Brave, Opera, Vivaldi: open the extensions page, turn on <b>Developer mode</b>, click <b>Load unpacked</b> and pick the folder.</li>
                <li>Firefox: open <span className="mono">about:debugging</span> → This Firefox → <b>Load Temporary Add-on</b> and pick <span className="mono">manifest.json</span>.</li>
                <li>
                  <div className="field-row">
                    <span className="mono path">{integration.extensionDir}</span>
                    <button className="btn" onClick={() => copy(integration.extensionDir)}><Icon name="copy" size={15} /> Copy</button>
                    <button className="btn" onClick={() => openPath(integration.extensionDir).catch((e) => onToast(String(e)))}><Icon name="folder" size={15} /> Open</button>
                  </div>
                </li>
              </ol>
            </details>
          </>
        )}
      </section>
    </>
  );
}
