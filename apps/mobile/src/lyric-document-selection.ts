import { parseLyrics, type LyricDocument, type LyricSource } from "./mobile-lyrics";

export const lyricQuality = (doc: LyricDocument) => !doc.timed ? 1 : doc.lines.some(line => [line, ...(line.background ?? [])]
  .some(row => row.words.some(word => Number.isFinite(word.startMs) && Number.isFinite(word.endMs) && word.endMs > word.startMs))) ? 3 : 2;

export function chooseLyricDocument(sources: LyricSource[]): LyricDocument | null {
  let best: LyricDocument | null = null;
  for (const source of sources) {
    try {
      const doc = parseLyrics(source);
      if (!doc.lines.length) continue;
      if (source.source === "external") return doc;
      if (!best || lyricQuality(doc) > lyricQuality(best)) best = doc;
    } catch { /* Optional malformed tags must not interrupt audio. */ }
  }
  return best;
}
