import type { LyricDocument, LyricSource } from "./mobile-lyrics";
import { chooseLyricDocument, lyricQuality } from "./lyric-document-selection";
import { fetchOnlineWordLyrics, type LyricTrack } from "./online-lyrics";
import type { TrackMetadata } from "./RemotePlayer";

export function lyricTrackMetadata(metadata: TrackMetadata, fallbackDuration = 0): LyricTrack {
  return { title: metadata.title || "", artist: metadata.artist || metadata.albumArtist || "", album: metadata.album, durationMs: metadata.durationMs || fallbackDuration };
}

export type LyricPreparationOptions = { ready: boolean; onlineEnabled: boolean };
type Snapshot = { document: LyricDocument | null; complete: boolean };
type Lookup = typeof fetchOnlineWordLyrics;

/** Transferable work, keyed by file content rather than picker/playback URI. */
export class PreparedFileLyrics {
  private controller = new AbortController();
  private listeners = new Set<() => void>();
  private snapshot: Snapshot = { document: null, complete: false };
  cancelled = false;
  constructor(readonly track: LyricTrack, readonly onlineEnabled: boolean, private readonly sources: Promise<LyricSource[]>, private readonly lookup: Lookup) {
    void this.run(sources, lookup);
  }
  getSnapshot = () => this.snapshot;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  matches(track: LyricTrack | undefined, onlineEnabled: boolean) {
    return !this.cancelled && !!track && this.onlineEnabled === onlineEnabled && this.track.title === track.title && this.track.artist === track.artist
      && this.track.album === track.album && Number.isFinite(track.durationMs) && (this.track.durationMs > 0) === (track.durationMs > 0) && Math.abs(this.track.durationMs - track.durationMs) <= 1500;
  }
  cancel() { this.cancelled = true; this.controller.abort(); this.listeners.clear(); this.snapshot = { document: null, complete: true }; }
  private needsOnline(document: LyricDocument | null) {
    return this.onlineEnabled && typeof this.track.title === "string" && !!this.track.title.trim()
      && typeof this.track.artist === "string" && !!this.track.artist.trim() && Number.isFinite(this.track.durationMs) && this.track.durationMs > 0
      && document?.source.source !== "external" && (!document || lyricQuality(document) < 3);
  }
  retry() {
    if (this.cancelled || !this.snapshot.complete || !this.needsOnline(this.snapshot.document)) return false;
    this.controller.abort();
    this.controller = new AbortController();
    this.publish(this.snapshot.document, false);
    void this.run(this.sources, this.lookup);
    return true;
  }
  private publish(document: LyricDocument | null, complete: boolean) {
    if (this.cancelled) return;
    this.snapshot = { document, complete }; for (const listener of this.listeners) listener();
  }
  private async run(sources: Promise<LyricSource[]>, lookup: Lookup) {
    let local: LyricDocument | null = null, words: LyricDocument | null = null;
    try {
      local = chooseLyricDocument(await sources);
      if (this.cancelled) return;
      const remote = this.needsOnline(local);
      this.publish(local, !remote);
      if (!remote) return;
      const result = await lookup(this.track, { signal: this.controller.signal, reference: local ?? undefined, onWordsReady: doc => { words = doc; this.publish(doc, false); } });
      this.publish(result ?? words ?? local, true);
    } catch { this.publish(words ?? local, true); }
  }
}

export type LyricImportToken = string | symbol;
type Slot = { token: LyricImportToken; hash?: string; track: LyricTrack; sources: Promise<LyricSource[]>; task?: PreparedFileLyrics };
const sameTrack = (a: LyricTrack, b: LyricTrack) => a.title === b.title && a.artist === b.artist && a.album === b.album && (a.durationMs > 0) === (b.durationMs > 0) && Math.abs(a.durationMs - b.durationMs) <= 1500;

/** At most one playing/opened file and one import target; no queue/history map,
 * no disk writes and no downloaded lyrics attached to persisted queue metadata. */
export class FileOpenLyrics {
  private options: LyricPreparationOptions = { ready: false, onlineEnabled: false };
  private current?: Slot;
  private pending?: Slot;
  private selectedHash?: string;
  private listeners = new Set<() => void>();
  private disposed = false;
  constructor(private lookup: Lookup = fetchOnlineWordLyrics) {}
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private changed() { for (const listener of this.listeners) listener(); }
  private start(slot: Slot | undefined) {
    if (slot && !slot.task && this.options.ready) slot.task = new PreparedFileLyrics(slot.track, this.options.onlineEnabled, slot.sources, this.lookup);
  }
  configure(options: LyricPreparationOptions) {
    if (this.disposed) return;
    if (this.options.ready === options.ready && this.options.onlineEnabled === options.onlineEnabled) return;
    this.options = options;
    for (const slot of [this.current, this.pending]) if (slot) { slot.task?.cancel(); slot.task = undefined; this.start(slot); }
    this.changed();
  }
  open(token: LyricImportToken, track: LyricTrack, sources: Promise<LyricSource[]>) {
    if (this.disposed) return;
    this.pending?.task?.cancel();
    this.pending = { token, track: { ...track }, sources: sources.catch(() => []) }; this.start(this.pending); this.changed();
  }
  bind(token: LyricImportToken, hash: string, track?: LyricTrack) {
    if (this.disposed) return;
    const slot = [this.current, this.pending].find(value => value?.token === token);
    if (!slot) return;
    slot.hash = hash;
    if (track && !sameTrack(slot.track, track)) { slot.task?.cancel(); slot.task = undefined; slot.track = { ...track }; this.start(slot); }
    if (this.selectedHash === hash) this.select(hash);
    this.changed();
  }
  peek(hash: string) { return this.current?.hash === hash ? this.current.task : this.pending?.hash === hash ? this.pending.task : undefined; }
  has(hash: string) { return this.current?.hash === hash || this.pending?.hash === hash; }
  select(hash: string) {
    if (this.disposed) return;
    this.selectedHash = hash;
    if (this.current?.hash !== hash) { this.current?.task?.cancel(); this.current = undefined; }
    if (this.pending?.hash === hash) { this.current = this.pending; this.pending = undefined; }
    // The playing queue can auto-advance while an import is still preparing.
    // Keep its one pending target until selection, replacement or import failure.
    this.changed();
  }
  discard(token: LyricImportToken) {
    if (this.pending?.token === token) { this.pending.task?.cancel(); this.pending = undefined; }
    if (this.current?.token === token) { this.current.task?.cancel(); this.current = undefined; }
    this.changed();
  }
  dispose() { this.disposed = true; this.listeners.clear(); this.current?.task?.cancel(); this.pending?.task?.cancel(); this.current = this.pending = undefined; }
}
