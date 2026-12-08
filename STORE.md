# Publishing the HyperLoad extension

Build the packages with `node scripts/package-extension.mjs` (or take them from the
`extension-store-packages` artifact of the Release workflow).

| Store | Upload | Account |
|---|---|---|
| Chrome Web Store | `hyperload-chrome-store.zip` | https://chrome.google.com/webstore/devconsole (one-time US$5 fee) |
| Microsoft Edge Add-ons | `hyperload-chrome-store.zip` | https://partner.microsoft.com/dashboard/microsoftedge (free) |
| Firefox Add-ons | `hyperload-firefox-store.zip` | https://addons.mozilla.org/developers/ (free) |

Opera, Brave and Vivaldi install from the Chrome Web Store.

## After the first upload (once per store)

The Chrome Web Store and Edge Add-ons give the extension its own ID. The app only answers
extensions it knows, so:

1. In `app/src-tauri/src/browser.rs` set `CHROME_WEB_STORE_ID`, `EDGE_ADDONS_ID` and
   `FIREFOX_STORE_URL`.
2. Tag a new release. From then on the installer offers the store extension to Chrome, Edge
   and Brave (each asks the user to enable it on its next start), and the app's **Set up**
   buttons open the store pages instead of the manual steps.

Firefox needs nothing extra: its ID `hyperload@hyperload.app` is fixed in the manifest.

## Listing text

**Name:** HyperLoad

**Summary (132 chars max):** Send browser downloads to HyperLoad, a fast download manager that splits files across connections and network links.

**Description:**

HyperLoad takes over downloads from your browser and finishes them faster. It downloads each
file over several connections at once and can combine Wi-Fi, Ethernet and phone tethering to
add their speeds together. Downloads pause and resume, survive restarts, and are checked
for consistency.

How it works:
• Click any download link as usual. The extension passes it to the HyperLoad app.
• Or right-click a link and choose "Download with HyperLoad".
• Small files (under 1 MB by default) stay in the browser. Change this in the popup.
• If the app is not running, the browser simply downloads as normal.

Requires the free HyperLoad app for Windows: https://github.com/RahulRachhoya/hyperload/releases/latest

**Category:** Productivity (Chrome, Edge) / Download Management (Firefox)

**Privacy policy URL:** https://github.com/RahulRachhoya/hyperload/blob/main/PRIVACY.md

## Permission justifications

| Permission | Why |
|---|---|
| `downloads` | See when a download starts, pause it, and cancel the browser's copy once HyperLoad has taken it over. |
| `nativeMessaging` | Hand the download to the HyperLoad app installed on the same computer. |
| `cookies` | Pass the site's cookies with the download so files behind a sign-in still download. They go only to the local app and are never stored. |
| `contextMenus` | The "Download with HyperLoad" item on links and media. |
| `storage` | Remember the on/off switch and the minimum file size. |
| Host permission `<all_urls>` | Read cookies for whichever site a download comes from. Downloads can come from any site. |

**Single purpose:** Send the user's browser downloads to the HyperLoad download manager app.

**Remote code:** None. All code ships in the package.

**Data use:** The download address, file name, referrer and cookies of a download go only to
the local app over native messaging. Nothing is sent to any server or sold or transferred.
