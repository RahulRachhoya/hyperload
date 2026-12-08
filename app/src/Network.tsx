import { useEffect, useState } from "react";
import { api, usable, type NetIf, type PathStat } from "./api";
import { Icon, Toggle } from "./ui";
import { bytes, linkColor, speed } from "./util";

const KIND_LABEL: Record<NetIf["kind"], string> = { ethernet: "Ethernet", wifi: "Wi-Fi", cellular: "Mobile data", other: "Network" };

export function NetworkPage({ links, onToast }: { links: PathStat[]; onToast: (m: string) => void }) {
  const [ifs, setIfs] = useState<NetIf[] | null>(null);
  const load = () => api.interfaces().then(setIfs).catch((e) => onToast(String(e)));
  useEffect(() => {
    load();
    const t = setInterval(load, 5000); // adapters come and go (tethering, Wi-Fi)
    return () => clearInterval(t);
  }, []);

  const toggle = async (i: NetIf, on: boolean) => {
    try {
      const updated = await api.setInterface(i.id, on);
      setIfs((all) => all?.map((x) => (x.id === i.id ? updated : x)) ?? null);
    } catch (e) {
      onToast(String(e));
    }
  };

  const ready = ifs?.filter((i) => usable(i) && i.enabled).length ?? 0;
  // Hide virtual adapters with no way out (WSL, Hyper-V switches) unless the user turned them on.
  const shown = ifs?.filter((i) => usable(i) || i.enabled || (i.up && i.physical)) ?? [];

  return (
    <>
      <div className="page-head">
        <div>
          <h2>Network links</h2>
          <p className="muted">
            HyperLoad splits each download across every enabled link. Connect Wi-Fi, Ethernet and phone tethering at the same time to add their speeds together.
          </p>
        </div>
        <div className={`badge ${ready > 1 ? "good" : ""}`}>
          <Icon name="bolt" size={16} /> {ready} link{ready === 1 ? "" : "s"} in use
        </div>
      </div>
      {ifs === null ? (
        <p className="muted">Looking for network adapters…</p>
      ) : (
        <div className="net-grid">
          {shown.map((i) => {
            const live = links.find((l) => l.id === i.id);
            const ok = usable(i);
            return (
              <article key={i.id} className={`panel net-card ${i.enabled && ok ? "" : "off"}`}>
                <div className="net-top">
                  <div className="net-icon"><Icon name={i.kind} size={22} /></div>
                  <div className="net-name">
                    <b>{i.name}</b>
                    <span className="muted">{KIND_LABEL[i.kind]}{i.default_route ? " · default route" : ""}</span>
                  </div>
                  <Toggle checked={i.enabled} label={`Use ${i.name}`} onChange={(v) => toggle(i, v)} />
                </div>
                <div className="net-body">
                  <div><span className="muted">Address</span><span className="mono">{i.ip ?? "—"}</span></div>
                  <div><span className="muted">Link speed</span><span>{i.link_bps ? `${Math.round(i.link_bps / 1e6)} Mbps` : "—"}</span></div>
                  <div><span className="muted">Now</span><span className="net-speed">{live ? <><i style={{ background: linkColor(i.id) }} />{speed(live.speed_bps)}</> : "Idle"}</span></div>
                  {live && <div><span className="muted">This session</span><span>{bytes(live.bytes)} · {live.connections} conn</span></div>}
                </div>
                {!ok && <div className="net-warn"><Icon name="alert" size={14} /> {i.up ? "No internet gateway on this adapter" : "Disconnected"}</div>}
              </article>
            );
          })}
        </div>
      )}
    </>
  );
}
