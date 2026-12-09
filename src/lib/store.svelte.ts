// Application state, built on Svelte 5 runes.

import { backend, type PlayerState, type Track } from "./api";
import { accentFromImage } from "./color";

export type View =
  | { name: "tracks" }
  | { name: "albums" }
  | { name: "artists" }
  | { name: "settings" }
  | { name: "album"; key: string }
  | { name: "artist"; artist: string };

export interface Album {
  key: string;
  title: string;
  artist: string;
  year: number | null;
  tracks: Track[];
  coverId: string;
}

export interface Artist {
  name: string;
  albums: Album[];
  trackCount: number;
}

const DIR_KEY = "music-player:dir";
const collator = new Intl.Collator("fr", { sensitivity: "base", numeric: true });

const normalize = (s: string) =>
  s.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase();

class Store {
  // ── Library ───────────────────────────────────────────────────────────────
  tracks = $state<Track[]>([]);
  musicDir = $state("");
  scanning = $state(false);
  loaded = $state(false);
  query = $state("");

  byId = $derived(new Map(this.tracks.map((t) => [t.id, t])));

  albums = $derived.by<Album[]>(() => {
    const map = new Map<string, Album>();
    for (const t of this.tracks) {
      const key = `${t.album}\u0000${t.artist}`;
      let a = map.get(key);
      if (!a) {
        a = { key, title: t.album, artist: t.artist, year: t.year, tracks: [], coverId: t.id };
        map.set(key, a);
      }
      a.tracks.push(t);
    }
    for (const a of map.values()) {
      a.tracks.sort((x, y) => (x.trackNumber ?? 1e9) - (y.trackNumber ?? 1e9) || collator.compare(x.title, y.title));
      a.coverId = a.tracks[0].id;
    }
    return [...map.values()].sort((x, y) => collator.compare(x.title, y.title));
  });

  artists = $derived.by<Artist[]>(() => {
    const map = new Map<string, Artist>();
    for (const a of this.albums) {
      let ar = map.get(a.artist);
      if (!ar) map.set(a.artist, (ar = { name: a.artist, albums: [], trackCount: 0 }));
      ar.albums.push(a);
      ar.trackCount += a.tracks.length;
    }
    return [...map.values()].sort((x, y) => collator.compare(x.name, y.name));
  });

  sortedTracks = $derived(
    [...this.tracks].sort((a, b) => collator.compare(a.title, b.title)),
  );

  filteredTracks = $derived.by(() => {
    const q = normalize(this.query.trim());
    if (!q) return this.sortedTracks;
    return this.sortedTracks.filter((t) => normalize(`${t.title} ${t.artist} ${t.album}`).includes(q));
  });

  filteredAlbums = $derived.by(() => {
    const q = normalize(this.query.trim());
    if (!q) return this.albums;
    return this.albums.filter((a) => normalize(`${a.title} ${a.artist}`).includes(q));
  });

  filteredArtists = $derived.by(() => {
    const q = normalize(this.query.trim());
    if (!q) return this.artists;
    return this.artists.filter((a) => normalize(a.name).includes(q));
  });

  // ── Player ────────────────────────────────────────────────────────────────
  player = $state<PlayerState>({
    status: "stopped",
    currentId: null,
    position: 0,
    duration: 0,
    volume: 0.8,
    shuffle: false,
    repeat: "none",
    queue: [],
    queueIndex: null,
  });

  /** Position interpolated every frame for a smooth progress bar. */
  livePosition = $state(0);
  current = $derived(this.player.currentId ? (this.byId.get(this.player.currentId) ?? null) : null);
  isPlaying = $derived(this.player.status === "playing");
  duration = $derived(this.player.duration || this.current?.duration || 0);
  upNext = $derived.by(() => {
    const i = this.player.queueIndex;
    if (i == null) return [];
    return this.player.queue
      .slice(i + 1, i + 51)
      .map((id) => this.byId.get(id))
      .filter((t): t is Track => !!t);
  });

  // ── UI ────────────────────────────────────────────────────────────────────
  view = $state<View>({ name: "tracks" });
  history = $state<View[]>([]);
  nowPlayingOpen = $state(false);
  toasts = $state<{ id: number; text: string }[]>([]);
  accent = $state("167 139 250");
  covers = $state<Record<string, string | null>>({});

  private syncedAt = 0;
  private syncedPos = 0;
  private coverQueue: string[] = [];
  private coverInflight = 0;
  private coverRequested = new Set<string>();

  async init() {
    backend.onState((s) => this.applyState(s));
    this.applyState(await backend.state());
    this.musicDir = localStorage.getItem(DIR_KEY) || (await backend.defaultDir());
    await this.scan(this.musicDir, true);
    this.loaded = true;
    this.frame();
  }

  private frame = () => {
    const p = this.player;
    const elapsed = p.status === "playing" ? (performance.now() - this.syncedAt) / 1000 : 0;
    const dur = this.duration;
    this.livePosition = dur ? Math.min(this.syncedPos + elapsed, dur) : this.syncedPos + elapsed;
    requestAnimationFrame(this.frame);
  };

  private applyState(s: PlayerState) {
    const changedTrack = s.currentId !== this.player.currentId;
    this.player = s;
    this.syncedAt = performance.now();
    this.syncedPos = s.position;
    if (changedTrack) this.updateAccent();
  }

  private async run(action: () => Promise<PlayerState>) {
    try {
      this.applyState(await action());
    } catch (e) {
      this.toast(String(e));
    }
  }

  // ── Actions ───────────────────────────────────────────────────────────────
  async scan(dir: string, silent = false) {
    if (!dir) return;
    this.scanning = true;
    try {
      const n = await backend.scan(dir);
      this.tracks = await backend.tracks();
      this.musicDir = dir;
      localStorage.setItem(DIR_KEY, dir);
      this.covers = {};
      this.coverRequested.clear();
      if (!silent) this.toast(`${n} titre${n > 1 ? "s" : ""} trouvé${n > 1 ? "s" : ""}`);
    } catch (e) {
      if (!silent) this.toast(String(e));
    } finally {
      this.scanning = false;
    }
  }

  async pickFolder() {
    const dir = await backend.pickFolder();
    if (dir) await this.scan(dir);
  }

  playList(list: Track[], index = 0) {
    if (!list.length) return;
    return this.run(() => backend.playQueue(list.map((t) => t.id), index));
  }

  shufflePlay(list: Track[]) {
    if (!list.length) return;
    const start = Math.floor(Math.random() * list.length);
    return this.run(async () => {
      if (!this.player.shuffle) await backend.toggleShuffle();
      return backend.playQueue(list.map((t) => t.id), start);
    });
  }

  toggle = () => {
    if (!this.current) {
      if (this.filteredTracks.length) this.playList(this.filteredTracks, 0);
      return;
    }
    return this.run(backend.toggle);
  };
  next = () => this.run(backend.next);
  previous = () => this.run(backend.previous);
  seek = (sec: number) => {
    this.syncedPos = sec;
    this.syncedAt = performance.now();
    this.livePosition = sec;
    return this.run(() => backend.seek(sec));
  };
  setVolume = (v: number) => {
    this.player.volume = v;
    return this.run(() => backend.setVolume(v));
  };
  toggleShuffle = () => this.run(backend.toggleShuffle);
  cycleRepeat = () => this.run(backend.cycleRepeat);

  // ── Navigation ────────────────────────────────────────────────────────────
  go(view: View) {
    const root = ["tracks", "albums", "artists", "settings"].includes(view.name);
    this.history = root ? [] : [...this.history, this.view];
    this.view = view;
    if (root) this.query = "";
  }

  back() {
    this.view = this.history.pop() ?? { name: "albums" };
  }

  toast(text: string) {
    const id = Date.now() + Math.random();
    this.toasts.push({ id, text });
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), 3500);
  }

  // ── Artwork ───────────────────────────────────────────────────────────────
  /** Request (lazily, max 4 in flight) the artwork of a track. */
  requestCover(id: string) {
    if (this.coverRequested.has(id)) return;
    this.coverRequested.add(id);
    this.coverQueue.push(id);
    this.pumpCovers();
  }

  private pumpCovers() {
    while (this.coverInflight < 4 && this.coverQueue.length) {
      const id = this.coverQueue.shift()!;
      this.coverInflight++;
      backend
        .artwork(id)
        .catch(() => null)
        .then((url) => {
          this.covers[id] = url;
          if (id === this.player.currentId) this.updateAccent();
        })
        .finally(() => {
          this.coverInflight--;
          this.pumpCovers();
        });
    }
  }

  private async updateAccent() {
    const id = this.player.currentId;
    if (!id) return;
    const url = this.covers[id];
    if (url === undefined) return this.requestCover(id);
    this.accent = url ? await accentFromImage(url) : "167 139 250";
  }
}

export const store = new Store();

export function fmtTime(sec: number): string {
  if (!isFinite(sec) || sec < 0) sec = 0;
  const s = Math.floor(sec);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${r}` : `${m}:${r}`;
}
