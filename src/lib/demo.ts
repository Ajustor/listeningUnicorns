// Demo backend: a fake library with simulated playback, used when the UI runs
// in a regular browser (no Tauri). Handy for UI work and previews.

import type { Backend, PlayerState, Track } from "./api";

const ALBUMS: { artist: string; album: string; year: number; hues: [number, number]; titles: string[] }[] = [
  { artist: "Nova Lune", album: "Marées hautes", year: 2023, hues: [262, 320], titles: ["Avant l'aube", "Marées hautes", "Sel", "Phare", "Courant d'air"] },
  { artist: "Les Ombres Douces", album: "Néons", year: 2021, hues: [190, 230], titles: ["Néons", "Boulevard", "Minuit passé", "Taxi", "Pluie fine", "Retour"] },
  { artist: "Kaïo", album: "Soleil de plomb", year: 2024, hues: [20, 45], titles: ["Chaleur", "Sable", "Mirage", "Oasis"] },
  { artist: "Echo Verde", album: "Forêt", year: 2019, hues: [120, 160], titles: ["Canopée", "Mousse", "Rivière", "Clairière", "Racines"] },
  { artist: "Nova Lune", album: "Satellites", year: 2020, hues: [280, 210], titles: ["Orbite", "Apesanteur", "Signal", "Retombée"] },
  { artist: "Maëlle & le Vent", album: "Carnets", year: 2022, hues: [340, 10], titles: ["Page blanche", "Lettre", "Encre", "Dernière ligne"] },
];

function artworkSvg(h1: number, h2: number, label: string): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 300">
<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
<stop offset="0" stop-color="hsl(${h1} 80% 62%)"/><stop offset="1" stop-color="hsl(${h2} 75% 38%)"/></linearGradient></defs>
<rect width="300" height="300" fill="url(#g)"/>
<circle cx="220" cy="80" r="90" fill="white" opacity=".12"/>
<circle cx="70" cy="240" r="120" fill="black" opacity=".12"/>
<text x="24" y="270" font-family="system-ui,sans-serif" font-size="26" font-weight="700" fill="white" opacity=".9">${label}</text>
</svg>`;
  return "data:image/svg+xml;base64," + btoa(unescape(encodeURIComponent(svg)));
}

export function createDemoBackend(): Backend {
  const tracks: Track[] = [];
  const art = new Map<string, string>();
  let n = 0;
  for (const a of ALBUMS) {
    const cover = artworkSvg(a.hues[0], a.hues[1], a.album);
    a.titles.forEach((title, i) => {
      const id = `demo-${n++}`;
      tracks.push({
        id,
        title,
        artist: a.artist,
        album: a.album,
        duration: 150 + ((n * 37) % 120),
        trackNumber: i + 1,
        year: a.year,
        genre: "Démo",
      });
      art.set(id, cover);
    });
  }

  const listeners = new Set<(s: PlayerState) => void>();
  let original: string[] = [];
  const s: PlayerState = {
    status: "stopped",
    currentId: null,
    position: 0,
    duration: 0,
    volume: 0.8,
    shuffle: false,
    repeat: "none",
    queue: [],
    queueIndex: null,
  };
  const snap = (): PlayerState => ({ ...s, queue: [...s.queue] });
  const emit = () => listeners.forEach((cb) => cb(snap()));

  const load = (i: number | null) => {
    s.queueIndex = i;
    const id = i == null ? null : s.queue[i];
    const t = tracks.find((x) => x.id === id);
    s.currentId = t?.id ?? null;
    s.duration = t?.duration ?? 0;
    s.position = 0;
    s.status = t ? "playing" : "stopped";
  };
  const shuffleQueue = () => {
    const cur = s.currentId;
    const rest = original.filter((x) => x !== cur).sort(() => Math.random() - 0.5);
    s.queue = cur ? [cur, ...rest] : rest;
    s.queueIndex = cur ? 0 : null;
  };
  const advance = (auto: boolean) => {
    if (s.queueIndex == null) return;
    if (auto && s.repeat === "one") return load(s.queueIndex);
    const nxt = s.queueIndex + 1;
    if (nxt < s.queue.length) load(nxt);
    else if (s.repeat === "all") load(0);
    else if (auto) {
      s.status = "stopped";
      s.position = 0;
    } else load(null);
  };

  setInterval(() => {
    if (s.status !== "playing") return;
    s.position += 0.25;
    if (s.position >= s.duration) advance(true);
    emit();
  }, 250);

  const ok = async () => snap();

  return {
    isDemo: true,
    defaultDir: async () => "~/Musique (démo)",
    scan: async () => {
      await new Promise((r) => setTimeout(r, 600));
      return tracks.length;
    },
    tracks: async () => tracks,
    artwork: async (id) => art.get(id) ?? null,
    state: ok,
    async playQueue(ids, index) {
      original = [...ids];
      s.queue = [...ids];
      load(index);
      if (s.shuffle) shuffleQueue();
      return snap();
    },
    async toggle() {
      if (s.status === "playing") s.status = "paused";
      else if (s.currentId) s.status = "playing";
      return snap();
    },
    async next() {
      advance(false);
      return snap();
    },
    async previous() {
      if (s.position > 3 || !s.queueIndex) s.position = 0;
      else load(s.queueIndex - 1);
      return snap();
    },
    async seek(sec) {
      s.position = Math.max(0, Math.min(sec, s.duration));
      return snap();
    },
    async setVolume(v) {
      s.volume = v;
      return snap();
    },
    async toggleShuffle() {
      s.shuffle = !s.shuffle;
      if (s.shuffle) shuffleQueue();
      else {
        s.queue = [...original];
        s.queueIndex = s.currentId ? s.queue.indexOf(s.currentId) : null;
      }
      return snap();
    },
    async cycleRepeat() {
      s.repeat = s.repeat === "none" ? "all" : s.repeat === "all" ? "one" : "none";
      return snap();
    },
    async onState(cb) {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    pickFolder: async () => null,
  };
}
