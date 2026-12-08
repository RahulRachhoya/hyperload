import { useEffect, useState } from "react";
import { api, type BrowserStatus, type Integration } from "./api";
import { Icon } from "./ui";

/** Live browser status; polls while shown so "Connected" appears as soon as the extension is added. */
export function useIntegration(every = 3000) {
  const [integration, setIntegration] = useState<Integration | null>(null);
  useEffect(() => {
    const load = () => api.integration().then(setIntegration).catch(() => {});
    load();
    const t = setInterval(load, every);
    return () => clearInterval(t);
  }, [every]);
  return integration;
}

const MANUAL_STEPS: Record<string, string> = {
  Firefox: "In the page that opened, click “Load Temporary Add-on” and pick manifest.json in the HyperLoad folder that opened. Firefox forgets it when it restarts until the store version is out.",
};
const CHROMIUM_STEPS = "In the page that opened, turn on Developer mode, then drag the HyperLoad extension folder that opened onto the page (or click “Load unpacked” and pick it).";

function Row({ b, onToast }: { b: BrowserStatus; onToast: (m: string) => void }) {
  const [steps, setSteps] = useState(false);
  const setup = async () => {
    try {
      const mode = await api.setupExtension(b.browser);
      if (mode === "manual") setSteps(true);
      else onToast(`Opened the HyperLoad page in ${b.browser}. Click “Add”.`);
    } catch (e) {
      onToast(String(e));
    }
  };
  return (
    <div className="browser-row">
      <div className="browser-line">
        <b>{b.browser}</b>
        {b.connected ? (
          <span className="state ok"><Icon name="check" size={14} /> Extension connected</span>
        ) : (
          <>
            <span className="state muted">Extension not added</span>
            <button className="btn" onClick={setup}>{b.store ? "Add extension" : "Set up"}</button>
          </>
        )}
      </div>
      {steps && !b.connected && <p className="steps">{MANUAL_STEPS[b.browser] ?? CHROMIUM_STEPS}</p>}
    </div>
  );
}

export function BrowserList({ integration, onToast }: { integration: Integration; onToast: (m: string) => void }) {
  const installed = integration.browsers.filter((b) => b.installed);
  if (installed.length === 0) return <p className="muted">No supported browser found.</p>;
  return (
    <div className="browser-list">
      {installed.map((b) => <Row key={b.browser} b={b} onToast={onToast} />)}
    </div>
  );
}

/** First-run recommendation, shown until a browser is connected or the user says not now. */
export function ConnectBanner({ onToast }: { onToast: (m: string) => void }) {
  const integration = useIntegration();
  const [hidden, setHidden] = useState(() => localStorage.getItem("connect-banner") === "dismissed");
  if (hidden || !integration || integration.browsers.some((b) => b.connected)) return null;
  return (
    <section className="panel connect">
      <div className="connect-head">
        <div>
          <h3>Catch downloads from your browser</h3>
          <p className="muted">Add the HyperLoad extension and every download link you click goes straight to HyperLoad. It takes a few seconds per browser.</p>
        </div>
        <button
          className="icon-btn"
          title="Not now"
          aria-label="Not now"
          onClick={() => {
            localStorage.setItem("connect-banner", "dismissed");
            setHidden(true);
          }}
        >
          <Icon name="x" size={16} />
        </button>
      </div>
      <BrowserList integration={integration} onToast={onToast} />
    </section>
  );
}
