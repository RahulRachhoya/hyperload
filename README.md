# HyperLoad

A download manager for Windows that downloads each file over several connections at once and
can combine your network links (Wi-Fi, Ethernet, phone tethering) to add their speeds together.

## Install

1. **App:** download `HyperLoad_x.y.z_x64-setup.exe` from the
   [latest release](https://github.com/RahulRachhoya/hyperload/releases/latest) and run it.
   No admin rights needed. Start HyperLoad once; it connects itself to your browsers.
2. **Browser extension:** install it from your browser's store (Chrome Web Store, Edge Add-ons,
   Firefox Add-ons; Brave, Opera and Vivaldi use the Chrome Web Store). Until the store
   listings are live, download `hyperload-extension.zip` from the release, unzip it and load it:
   - Chrome, Edge, Brave, Opera, Vivaldi: extensions page → Developer mode → **Load unpacked**.
   - Firefox: `about:debugging` → This Firefox → **Load Temporary Add-on** → `manifest.json`.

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
