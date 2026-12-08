// Build the extension zips into target/extension/:
//   hyperload-extension.zip         manual install (keeps the fixed key, so the app recognises it)
//   hyperload-chrome-store.zip      Chrome Web Store and Edge Add-ons (stores reject "key")
//   hyperload-firefox-store.zip     Firefox Add-ons (event page instead of service worker)
// Usage: node scripts/package-extension.mjs
import { cpSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { join } from "node:path";

const src = "extension";
const out = join("target", "extension");
const base = JSON.parse(readFileSync(join(src, "manifest.json"), "utf8"));

const variants = {
  "hyperload-extension": (m) => m,
  "hyperload-chrome-store": ({ key, browser_specific_settings, background, ...m }) => ({
    ...m,
    background: { service_worker: background.service_worker },
  }),
  "hyperload-firefox-store": ({ key, background, ...m }) => ({ ...m, background: { scripts: background.scripts } }),
};

rmSync(out, { recursive: true, force: true });
for (const [name, shape] of Object.entries(variants)) {
  const dir = join(out, name);
  cpSync(src, dir, { recursive: true });
  writeFileSync(join(dir, "manifest.json"), JSON.stringify(shape(structuredClone(base)), null, 2) + "\n");
  // bsdtar ships with Windows 10+ and writes forward-slash paths, which the stores require.
  execFileSync("tar", ["-a", "-c", "-f", join("..", `${name}.zip`), ...readdirSync(dir)], { cwd: dir });
  console.log(`${name}.zip`);
}
