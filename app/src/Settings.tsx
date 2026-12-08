import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { openPath } from "@tauri-apps/plugin-opener";
import { api, type Settings, type Theme } from "./api";
import { BrowserList, useIntegration } from "./Browsers";
import { Icon, Toggle } from "./ui";

const THEMES: [Theme, string, string][] = [["system", "System", "monitor"], ["light", "Light", "sun"], ["dark", "Dark", "moon"]];

export function SettingsPage({ settings, onSaved, onToast }: { settings: Settings; onSaved: (s: Settings) => void; onToast: (m: string) => void }) {
  const integration = useIntegration();

  const save = async (patch: Partial<Settings>) => {
    onSaved({ ...settings, ...patch }); // feel instant; the reply below has the final values
    try {
      onSaved(await api.saveSettings({ ...settings, ...patch }));
    } catch (e) {
      onToast(String(e));
    }
  };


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
            <b>Browser extension</b>
            <span className="muted">Add it once in each browser you use.</span>
          </div>
        </div>
        {integration ? <BrowserList integration={integration} onToast={onToast} /> : <p className="muted">Looking for browsers…</p>}
      </section>
    </>
  );
}
