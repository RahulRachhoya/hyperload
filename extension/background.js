// HyperLoad browser integration: Chrome, Edge, Brave, Opera, Vivaldi (service worker) and
// Firefox (event page) share this file. When the browser starts a download, pause it, hand it to
// the HyperLoad app over native messaging, and cancel the browser's copy once the app accepts.
// If the app is missing or refuses, the browser simply carries on with its own download.

const api = globalThis.browser ?? globalThis.chrome;
const HOST = "com.hyperload.host";
const DEFAULTS = { enabled: true, minSizeMB: 1 };

/** Which browser this is, so the app can show where the extension is set up. */
async function browserName() {
  if (api.runtime.getBrowserInfo) return (await api.runtime.getBrowserInfo()).name; // "Firefox"
  const brands = (navigator.userAgentData?.brands ?? []).map((b) => b.brand);
  const known = { "Microsoft Edge": "Edge", Brave: "Brave", Opera: "Opera", Vivaldi: "Vivaldi", "Google Chrome": "Chrome" };
  return Object.entries(known).find(([brand]) => brands.includes(brand))?.[1] ?? "Chromium";
}

const ping = async () => api.runtime.sendNativeMessage(HOST, { type: "ping", browser: await browserName() });

const settings = async () => ({ ...DEFAULTS, ...(await api.storage.local.get(DEFAULTS)) });

async function cookieHeader(url) {
  try {
    const cookies = await api.cookies.getAll({ url });
    return cookies.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch {
    return ""; // no host permission for this site, or cookies blocked
  }
}

const basename = (path) => (path || "").split(/[\\/]/).pop();

/** Ask the HyperLoad app to download `url`. Resolves to the app's reply ({ ok, error? }). */
async function handOff(url, filename, referrer) {
  return api.runtime.sendNativeMessage(HOST, {
    type: "download",
    url,
    filename: basename(filename),
    referrer: referrer || "",
    cookies: await cookieHeader(url),
    userAgent: navigator.userAgent,
  });
}

function badge(text, color) {
  api.action.setBadgeBackgroundColor?.({ color });
  api.action.setBadgeText({ text });
  setTimeout(() => api.action.setBadgeText({ text: "" }), 4000);
}

api.downloads.onCreated.addListener(async (item) => {
  const s = await settings();
  const url = item.finalUrl || item.url;
  if (!s.enabled || item.incognito || !/^https?:/i.test(url)) return;
  if (item.totalBytes > 0 && item.totalBytes < s.minSizeMB * 1024 * 1024) return; // small: let the browser do it

  await api.downloads.pause(item.id).catch(() => {});
  try {
    const reply = await handOff(url, item.filename, item.referrer);
    if (!reply?.ok) throw new Error(reply?.error || "HyperLoad did not accept the download");
    await api.downloads.cancel(item.id).catch(() => {});
    await api.downloads.erase({ id: item.id }).catch(() => {});
    badge("✓", "#22c55e");
  } catch (e) {
    console.warn("HyperLoad hand-off failed, the browser keeps the download:", e);
    await api.downloads.resume(item.id).catch(() => {});
    badge("!", "#ef4444");
  }
});

// Right-click "Download with HyperLoad" on links and media.
api.runtime.onInstalled.addListener(({ reason }) => {
  // First install without the app: show where to get it.
  ping().catch(() => {
    if (reason === "install") api.tabs.create({ url: "https://github.com/RahulRachhoya/hyperload/releases/latest" });
  });
  api.contextMenus.create({
    id: "hyperload",
    title: "Download with HyperLoad",
    contexts: ["link", "video", "audio", "image"],
  });
});

api.contextMenus.onClicked.addListener(async (info, tab) => {
  const url = info.linkUrl || info.srcUrl;
  if (!url || !/^https?:/i.test(url)) return;
  try {
    const reply = await handOff(url, "", tab?.url);
    badge(reply?.ok ? "✓" : "!", reply?.ok ? "#22c55e" : "#ef4444");
  } catch (e) {
    console.warn("HyperLoad is not reachable:", e);
    badge("!", "#ef4444");
  }
});

// Tell the app the extension is alive in this browser.
api.runtime.onStartup.addListener(() => ping().catch(() => {}));
