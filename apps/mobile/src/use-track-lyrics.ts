import * as DocumentPicker from "expo-document-picker";
import React from "react";
import { readExternalLyric, releaseLyricPickerCopy, readFileLyrics } from "./lyric-files";
import { lyricSources, parseLyrics, type LyricDocument, type LyricSource } from "./mobile-lyrics";
import { fetchOnlineWordLyrics, type LyricTrack } from "./online-lyrics";
import { chooseLyricDocument as choose, lyricQuality as quality } from "./lyric-document-selection";
import type { PreparedFileLyrics } from "./file-open-lyrics";

export function useTrackLyrics({ uri, metadataLyrics, active, attach, onlineEnabled = false, track, preparation }: {
  uri: string; metadataLyrics: unknown; active: boolean; attach?(uri: string, source: LyricSource): void; onlineEnabled?: boolean; track?: LyricTrack; preparation?: PreparedFileLyrics;
}) {
  const [resolved, setResolved] = React.useState<{ uri: string; lyrics: unknown; lookupKey: string; document: LyricDocument } | null>(null);
  const [loading, setLoading] = React.useState(false);
  const [importing, setImporting] = React.useState(false);
  const [error, setError] = React.useState("");
  const [retryAttempt, setRetryAttempt] = React.useState(0);
  const onlineAvailable = onlineEnabled && typeof track?.title === "string" && !!track.title.trim()
    && typeof track.artist === "string" && !!track.artist.trim()
    && Number.isFinite(track.durationMs) && track.durationMs > 0;
  const lookupKey = JSON.stringify([onlineEnabled, track?.title, track?.artist, track?.album, track?.durationMs]);
  const latestDocument = React.useRef<LyricDocument | null>(null);
  const setDocument = (document: LyricDocument | null) => {
    latestDocument.current = document;
    setResolved(document ? { uri, lyrics: metadataLyrics, lookupKey, document } : null);
  };
  const document = resolved?.uri === uri && resolved.lyrics === metadataLyrics && resolved.lookupKey === lookupKey ? resolved.document : null;
  const generation = React.useRef(0), currentUri = React.useRef(uri), loadedKey = React.useRef<{ uri: string; lyrics: unknown; lookupKey: string; completed: boolean; preparation?: PreparedFileLyrics } | undefined>(undefined); currentUri.current = uri;
  React.useEffect(() => {
    const token = ++generation.current;
    if (loadedKey.current?.uri !== uri || loadedKey.current?.lyrics !== metadataLyrics || loadedKey.current?.lookupKey !== lookupKey) { setDocument(null); setError(""); loadedKey.current = { uri, lyrics: metadataLyrics, lookupKey, completed: false, preparation }; }
    else if (loadedKey.current.preparation !== preparation) loadedKey.current = { ...loadedKey.current, preparation, completed: false };
    setLoading(false);
    if (!active || !uri || loadedKey.current?.completed) return;
    let cancelled = false;
    let detachPreparation: (() => void) | undefined;
    const controller = new AbortController();
    const publish = (doc: LyricDocument | null, completed = true) => { if (!cancelled && token === generation.current) { if (loadedKey.current) loadedKey.current.completed = completed; setDocument(doc); } };
    setLoading(true);
    void (async () => {
      const supplied = choose(lyricSources(metadataLyrics));
      if (supplied?.source.source === "external" || supplied && quality(supplied) === 3) { publish(supplied); return; }
      if (preparation?.matches(track, onlineEnabled)) {
        const update = () => {
          const snapshot = preparation.getSnapshot();
          publish(snapshot.document ?? supplied, snapshot.complete);
          if (!cancelled && token === generation.current) setLoading(!snapshot.document && !supplied && !snapshot.complete);
        };
        detachPreparation = preparation.subscribe(update); update(); return;
      }
      let embedded: LyricDocument | null = null;
      if (uri.startsWith("file:")) {
        try { embedded = choose(await readFileLyrics(uri, () => cancelled || token !== generation.current)); } catch { /* Keep supplied tags and allow optional word lookup. */ }
      }
      const local = embedded && (!supplied || quality(embedded) > quality(supplied)) ? embedded : supplied;
      const lookup = onlineAvailable && (!local || quality(local) < 3);
      publish(local, !lookup);
      if (!cancelled && token === generation.current) setLoading(false);
      if (lookup && track && !cancelled) {
        let wordsReady: LyricDocument | null = null;
        const online = await fetchOnlineWordLyrics(track, { signal: controller.signal, reference: local ?? undefined, onWordsReady: doc => { wordsReady = doc; publish(doc, false); } }).catch(() => null);
        const result = online ?? wordsReady;
        publish(result && quality(result) === 3 ? result : local);
      }
    })().catch(() => { publish(choose(lyricSources(metadataLyrics))); }).finally(() => { if (!detachPreparation && !cancelled && token === generation.current) setLoading(false); });
    return () => { cancelled = true; detachPreparation?.(); controller.abort(); };
  }, [uri, metadataLyrics, active, lookupKey, preparation, retryAttempt]);
  const retryOnline = React.useCallback(() => {
    const loaded = loadedKey.current, ready = latestDocument.current;
    if (!active || !uri || !onlineAvailable || !loaded?.completed || loaded.uri !== uri
      || loaded.lyrics !== metadataLyrics || loaded.lookupKey !== lookupKey
      || ready && (ready.source.source === "external" || quality(ready) >= 3)) return;
    if (preparation?.matches(track, onlineEnabled)) { preparation.retry(); return; }
    loaded.completed = false;
    setRetryAttempt(value => value + 1);
  }, [active, uri, onlineAvailable, lookupKey, metadataLyrics, preparation]);
  const importLyrics = React.useCallback(async () => {
    if (!uri || importing) return;
    const sourceUri = uri; setImporting(true); setError("");
    let pickerUri = "";
    try {
      const result = await DocumentPicker.getDocumentAsync({ type: "*/*", copyToCacheDirectory: true, multiple: false });
      if (result.canceled || !result.assets[0]) return;
      const file = result.assets[0]; pickerUri = file.uri;
      const source = await readExternalLyric(file.uri, file.name, file.size);
      if (currentUri.current !== sourceUri) return;
      attach?.(sourceUri, source); setDocument(parseLyrics(source));
    } catch (e) { if (currentUri.current === sourceUri) setError(e instanceof Error ? e.message : String(e)); }
    finally { if (pickerUri) await releaseLyricPickerCopy(pickerUri); setImporting(false); }
  }, [uri, metadataLyrics, lookupKey, importing, attach]);
  const changed = loadedKey.current?.uri !== uri || loadedKey.current?.lyrics !== metadataLyrics || loadedKey.current?.lookupKey !== lookupKey;
  return { document, loading: loading || (active && !!uri && changed), importing, error, importLyrics, retryOnline };
}
