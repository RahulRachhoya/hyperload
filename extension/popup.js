const api = globalThis.browser ?? globalThis.chrome;
const HOST = "com.hyperload.host";
const $ = (id) => document.getElementById(id);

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
    $("hint").textContent = "Install and start the HyperLoad app once; it registers itself with your browsers.";
  }
})();

$("enabled").addEventListener("change", (e) => api.storage.local.set({ enabled: e.target.checked }));
$("min").addEventListener("change", (e) => api.storage.local.set({ minSizeMB: Math.max(0, Number(e.target.value) || 0) }));
$("open").addEventListener("click", async () => {
  await api.runtime.sendNativeMessage(HOST, { type: "show" }).catch(() => {});
  window.close();
});
