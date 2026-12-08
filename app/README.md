# HyperLoad desktop app

Tauri 2 + React. The download engine is the `hyperload-engine` crate in `../engine`.

```
npm install
npx tauri dev          # run with hot reload
npx tauri build        # release exe + NSIS installer (target/release/bundle/nsis)
```

## Browser integration

On start the app registers itself (HKCU, no admin) as the native-messaging host
`com.hyperload.host` for Chrome, Edge, Brave, Vivaldi, Chromium, Opera and Firefox.
The same exe runs in host mode when a browser starts it.

The extension in `../extension` works in all of them:

- Chromium browsers: extensions page → Developer mode → Load unpacked → `extension/`.
  Its fixed `key` gives the ID `lbbeafdcmjenimeobhbplpbkchopgmio` that the host allows.
- Firefox: `about:debugging` → This Firefox → Load Temporary Add-on → `extension/manifest.json`
  (lasts until Firefox restarts; a permanent install needs signing on addons.mozilla.org).

When the extension is off or the app is missing, the browser keeps its own download.
