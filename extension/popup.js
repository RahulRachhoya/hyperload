const api = globalThis.browser ?? globalThis.chrome;
const HOST = "com.hyperload.host";
const DOWNLOAD_PAGE = "https://github.com/RahulRachhoya/hyperload/releases/latest";
const $ = (id) => document.getElementById(id);
let connected = true;

(async () => {
  const s = await api.storage.local.get({ enabled: true, minSizeMB: 1 });
  $("enabled").checked = s.enabled;
  $("min").value = s.minSizeMB;

  try {
    const reply = await api.runtime.sendNativeMessage(HOST, { type: "ping" });
    $("dot").className = "dot ok";
    $("state").textContent = `Connected to HyperLoad ${reply.version}`;
  } catch {
    $("dot").className = "dot bad";
    $("state").textContent = "HyperLoad app not found";
    $("open").textContent = "Download HyperLoad for Windows";
    connected = false;
    $("hint").textContent = "Install the app and start it once. It connects to your browsers by itself.";
  }
})();

$("enabled").addEventListener("change", (e) => api.storage.local.set({ enabled: e.target.checked }));
$("min").addEventListener("change", (e) => api.storage.local.set({ minSizeMB: Math.max(0, Number(e.target.value) || 0) }));
$("open").addEventListener("click", async () => {
  if (connected) await api.runtime.sendNativeMessage(HOST, { type: "show" }).catch(() => {});
  else await api.tabs.create({ url: DOWNLOAD_PAGE });
  window.close();
});
