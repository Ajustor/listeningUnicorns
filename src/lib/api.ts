// Thin typed wrapper over the Tauri commands.
// Outside Tauri (plain browser, `npm run dev`), a demo backend is used so the
// interface can be previewed without the native app.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { createDemoBackend } from "./demo";

export interface Track {
  id: string;
  title: string;
  artist: string;
  album: string;
  /** seconds, 0 when unknown */
  duration: number;
  trackNumber: number | null;
  year: number | null;
  genre: string | null;
}

export type Status = "stopped" | "playing" | "paused";
export type Repeat = "none" | "all" | "one";

export interface PlayerState {
  status: Status;
  currentId: string | null;
  position: number;
  duration: number;
  volume: number;
  shuffle: boolean;
  repeat: Repeat;
  queue: string[];
  queueIndex: number | null;
}

export interface Backend {
  defaultDir(): Promise<string>;
  scan(dir: string): Promise<number>;
  tracks(): Promise<Track[]>;
  artwork(id: string): Promise<string | null>;
  state(): Promise<PlayerState>;
  playQueue(ids: string[], index: number): Promise<PlayerState>;
  toggle(): Promise<PlayerState>;
  next(): Promise<PlayerState>;
  previous(): Promise<PlayerState>;
  seek(seconds: number): Promise<PlayerState>;
  setVolume(volume: number): Promise<PlayerState>;
  toggleShuffle(): Promise<PlayerState>;
  cycleRepeat(): Promise<PlayerState>;
  onState(cb: (s: PlayerState) => void): Promise<UnlistenFn>;
  pickFolder(): Promise<string | null>;
  readonly isDemo: boolean;
}

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const tauriBackend: Backend = {
  isDemo: false,
  defaultDir: () => invoke("library_default_dir"),
  scan: (dir) => invoke("library_scan", { dir }),
  tracks: () => invoke("library_tracks"),
  artwork: (id) => invoke("track_artwork", { id }),
  state: () => invoke("player_state"),
  playQueue: (ids, index) => invoke("player_play_queue", { ids, index }),
  toggle: () => invoke("player_toggle"),
  next: () => invoke("player_next"),
  previous: () => invoke("player_previous"),
  seek: (seconds) => invoke("player_seek", { seconds }),
  setVolume: (volume) => invoke("player_set_volume", { volume }),
  toggleShuffle: () => invoke("player_toggle_shuffle"),
  cycleRepeat: () => invoke("player_cycle_repeat"),
  onState: (cb) => listen<PlayerState>("player://state", (e) => cb(e.payload)),
  async pickFolder() {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const res = await open({ directory: true, multiple: false, title: "Choisir le dossier de musique" });
      return typeof res === "string" ? res : null;
    } catch {
      // Folder picking is not available on every platform (e.g. Android).
      return null;
    }
  },
};

export const backend: Backend = isTauri ? tauriBackend : createDemoBackend();
