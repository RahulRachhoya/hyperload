import { invoke } from "@tauri-apps/api/core";

export type Status = "queued" | "downloading" | "paused" | "completed" | "failed" | "cancelled";

export interface Download {
  id: number;
  url: string;
  dest_dir: string;
  filename: string;
  size: number | null;
  ranges: boolean;
  status: Status;
  error: string | null;
  final_path: string | null;
  downloaded: number;
}

export interface Segment {
  id: number;
  start: number;
  end: number | null;
  done: number;
  status: "pending" | "active" | "done" | "failed";
  interface: string | null;
}

export interface NetIf {
  id: string;
  name: string;
  kind: "ethernet" | "wifi" | "cellular" | "other";
  ip: string | null;
  up: boolean;
  gateway: boolean;
  default_route: boolean;
  physical: boolean;
  link_bps: number | null;
  enabled: boolean;
}

export interface PathStat {
  id: string;
  name: string;
  connections: number;
  bytes: number;
  speed_bps: number;
}

export type EngineEvent =
  | { type: "progress"; id: number; downloaded: number; total: number | null; speed_bps: number; active: number; paths: PathStat[] }
  | { type: "state"; id: number; status: Status; error: string | null };

export type Theme = "system" | "light" | "dark";

export interface Settings {
  theme: Theme;
  downloadDir: string;
  workers: number;
  maxActive: number;
  browserIntegration: boolean;
  showOnBrowserDownload: boolean;
}

export interface BrowserStatus {
  browser: string;
  installed: boolean;
  registered: boolean;
  connected: boolean;
  store: boolean;
}

export interface Integration {
  browsers: BrowserStatus[];
  extensionDir: string;
}

export const usable = (i: NetIf) => i.up && i.gateway && !!i.ip;

export const api = {
  list: () => invoke<Download[]>("list_downloads"),
  segments: (id: number) => invoke<Segment[]>("download_segments", { id }),
  add: (url: string, dir?: string) => invoke<number>("add_download", { url, dir }),
  pause: (id: number) => invoke<void>("pause_download", { id }),
  resume: (id: number) => invoke<void>("resume_download", { id }),
  cancel: (id: number) => invoke<void>("cancel_download", { id }),
  remove: (id: number, deleteFile: boolean) => invoke<void>("remove_download", { id, deleteFile }),
  interfaces: () => invoke<NetIf[]>("interfaces"),
  setInterface: (id: string, enabled: boolean) => invoke<NetIf>("set_interface_enabled", { id, enabled }),
  settings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  integration: () => invoke<Integration>("browser_integration"),
  setupExtension: (browser: string) => invoke<"store" | "manual">("setup_extension", { browser }),
};
