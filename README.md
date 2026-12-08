# HyperLoad

A download manager for Windows that downloads each file over several connections at once and
can combine your network links (Wi-Fi, Ethernet, phone tethering) to add their speeds together.

## Install

1. **App:** download `HyperLoad_x.y.z_x64-setup.exe` from the
   [latest release](https://github.com/RahulRachhoya/hyperload/releases/latest) and run it.
   No admin rights needed. The installer connects HyperLoad to every supported browser.
2. **Browser extension:** when HyperLoad opens it lists your browsers with a **Set up** button
   each. The extension ships inside the app, so there is nothing else to download:
   - Chrome, Edge, Brave, Opera, Vivaldi: Set up opens the extensions page and the extension
     folder; turn on Developer mode and drag the folder onto the page.
   - Firefox: Set up opens `about:debugging`; click **Load Temporary Add-on** and pick `manifest.json`.

   Once the store listings are live (see [STORE.md](STORE.md)), Set up opens the store page
   instead, and Chrome, Edge and Brave offer the extension by themselves after install.

Then click download links as usual. Files over 1 MB go to HyperLoad; if the app is not running
the browser downloads them itself.

## Features

- Parallel, resumable downloads with integrity checks (ETag / Last-Modified, Content-Range).
- Multi-link downloads with per-link speeds and automatic failover.
- Queue, pause/resume, history, light/dark/system theme, tray icon.
- Cookies from the browser are kept in memory only. See [PRIVACY.md](PRIVACY.md).

## Build

Requires Rust (stable) and Node.js 22+.

```
cargo test -p hyperload-engine          # engine tests
cd app && npm install && npx tauri dev  # run the app
npx tauri build                         # installer in target/release/bundle/nsis
node scripts/package-extension.mjs      # extension zips in target/extension
```

Releases: push a tag `vX.Y.Z` and the Release workflow builds and publishes everything.
Store publishing steps: [STORE.md](STORE.md).

Layout: `engine/` download engine and `hyperload-cli`, `app/` Tauri desktop app,
`extension/` browser extension.
