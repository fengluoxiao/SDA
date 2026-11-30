import { parseLyrics, type LyricDocument } from "./mobile-lyrics";
import { qrcContent, qrcRows, qrcToLys, unpackQrc, type QrcRow } from "./qrc-lyrics";

export type LyricTrack = { title: string; artist: string; album?: string; durationMs: number };
type Candidate = { id: string; mid?: string; title: string; artists: string[]; album: string; durationMs: number };
type Options = { signal?: AbortSignal; fetcher?: typeof fetch; timeoutMs?: number; onWordsReady?(document: LyricDocument): void };
const normalize = (value: string) => (typeof value.normalize === "function" ? value.normalize("NFKC") : value).toLowerCase().replace(/[\p{P}\p{Z}\s]/gu, "");

/** Exact title/artist and close duration are required; never substitute a live,
 * cover or different part solely because its search result is ranked first. */
export function matchingLyricTracks(track: LyricTrack, rows: Candidate[]): Candidate[] {
  if (!track.title.trim() || !track.artist.trim() || !Number.isFinite(track.durationMs) || track.durationMs <= 0) return [];
  const title = normalize(track.title), artist = normalize(track.artist);
  const candidates = rows.filter(row => normalize(row.title) === title && row.artists.some(value => normalize(value) === artist)
    && Number.isFinite(row.durationMs) && Math.abs(row.durationMs - track.durationMs) <= 1500);
  const album = normalize((track.album ?? "").replace(/\s*[-–]\s*EP$/i, ""));
  return candidates.sort((a, b) => Number(!!album && normalize(b.album).includes(album)) - Number(!!album && normalize(a.album).includes(album))
    || Math.abs(a.durationMs - track.durationMs) - Math.abs(b.durationMs - track.durationMs)).filter((row,index,list)=>list.findIndex(value=>value.id===row.id)===index).slice(0,4);
}
export const matchingLyricTrack = (track: LyricTrack, rows: Candidate[]) => matchingLyricTracks(track, rows)[0] ?? null;

function wordTimed(doc: LyricDocument, durationMs: number): boolean {
  let count = 0;
  for (const line of doc.lines) for (const word of line.words) {
    if (!Number.isFinite(word.startMs) || !Number.isFinite(word.endMs) || word.startMs < 0 || word.endMs > durationMs + 2000 || word.endMs < word.startMs) return false;
    if (word.endMs > word.startMs && word.text.trim()) count++;
  }
  return count >= 2;
}
function annotate(doc: LyricDocument, rows: QrcRow[], kind: "translation" | "romanization") {
  for (const line of doc.lines) {
    const nearest = rows.filter(row => Math.abs(row.startMs - line.startMs) <= 500).sort((a, b) => Math.abs(a.startMs - line.startMs) - Math.abs(b.startMs - line.startMs))[0];
    if (nearest && normalize(nearest.text) !== normalize(line.text)) line[kind] = nearest.text;
  }
}

/** Search metadata only. Candidate retries remain bounded to the same exact
 * title/artist and close duration; an unavailable release is not the song. */
export async function fetchOnlineWordLyrics(track: LyricTrack, options: Options = {}): Promise<LyricDocument | null> {
  if (!track.title?.trim() || !track.artist?.trim() || !Number.isFinite(track.durationMs) || track.durationMs <= 0 || options.signal?.aborted) return null;
  const fetcher = options.fetcher ?? globalThis.fetch;
  if (!fetcher) return null;
  const controller = new AbortController();
  const abort = () => controller.abort(); options.signal?.addEventListener("abort", abort);
  const timer = setTimeout(abort, options.timeoutMs ?? 10000);
  const query = encodeURIComponent(track.artist + " " + track.title);
  const request = async (url: string, provider: "qq" | "netease", body?: unknown) => {
    if (controller.signal.aborted) throw Error("Lyric request cancelled");
    const attempt = new AbortController(), cancel = () => attempt.abort();
    controller.signal.addEventListener("abort", cancel);
    const deadline = setTimeout(cancel, 2200);
    try {
      const response = await fetcher(url, { method: body ? "POST" : "GET", signal: attempt.signal,
        headers: { Referer: provider === "qq" ? "https://y.qq.com/" : "https://music.163.com/", ...(body ? { "Content-Type": "application/json" } : {}) },
        ...(body ? { body: JSON.stringify(body) } : {}) });
      if (!response.ok || Number(response.headers?.get("content-length")) > 1024 * 1024) throw Error("Lyric request failed");
      const text = await response.text(); if (text.length > 1024 * 1024) throw Error("Lyric response too large");
      return JSON.parse(text);
    } finally { clearTimeout(deadline); controller.signal.removeEventListener("abort", cancel); }
  };
  const qqDocument = async (candidate: Candidate): Promise<LyricDocument | null> => {
    const response = await request("https://u.y.qq.com/cgi-bin/musicu.fcg", "qq", {
      comm: { ct: 24, cv: 0, platform: "yqq.json" }, request: { module: "music.musichallSong.PlayLyricInfo", method: "GetPlayLyricInfo",
        param: { songID: Number(candidate.id), crypt: 0, qrc: 1, qrc_t: 0, trans: 1, roma: 1, type: 0, interval: Math.round(candidate.durationMs / 1000) } } });
    const data = response?.request?.data;
    if (response?.code !== 0 || response?.request?.code !== 0 || typeof data?.lyric !== "string") return null;
    const rows = qrcRows(await unpackQrc(data.lyric, controller.signal)), text = qrcToLys(rows);
    if (!text || controller.signal.aborted) return null;
    const doc = parseLyrics({ text, format: "lys", source: "online", provider: "qq", name: track.title + ".lys" });
    if (!wordTimed(doc, track.durationMs)) return null;
    options.onWordsReady?.({ ...doc, lines: doc.lines.map(line => ({ ...line })) });
    for (const [key, kind] of [["trans", "translation"], ["roma", "romanization"]] as const) {
      if (typeof data[key] === "string" && data[key]) {
        try {
          const annotation = await unpackQrc(data[key], controller.signal), rows = qrcRows(annotation);
          annotate(doc, rows.length ? rows : parseLyrics({ text: qrcContent(annotation) }).lines.map(line => ({ ...line, syllables: "" })), kind);
        } catch { /* Optional annotations must not hide usable word timing. */ }
      }
    }
    return controller.signal.aborted ? null : doc;
  };
  try {
    let qqCandidates: Candidate[] = [];
    for (const endpoint of ["search_for_qq_cp", "client_search_cp"]) {
      if (controller.signal.aborted) return null;
      try {
        const search = await request(`https://c.y.qq.com/soso/fcgi-bin/${endpoint}?format=json&w=${query}&p=1&n=10`, "qq");
        const rows = Array.isArray(search?.data?.song?.list) ? search.data.song.list : [];
        qqCandidates = matchingLyricTracks(track, rows.flatMap((row: any): Candidate[] =>
          row && /^\d+$/.test(String(row.songid)) && /^[a-z\d]+$/i.test(row.songmid ?? "") && typeof row.songname === "string" ? [{ id: String(row.songid), mid: row.songmid, title: row.songname,
            artists: Array.isArray(row.singer) ? row.singer.flatMap((s: any) => typeof s?.name === "string" ? [s.name] : []) : [], album: typeof row.albumname === "string" ? row.albumname : "", durationMs: Number(row.interval) * 1000 }] : []));
        if (qqCandidates.length) break;
      } catch { /* A broken legacy search endpoint cannot disable the provider. */ }
    }
    for (const candidate of qqCandidates) {
      if (controller.signal.aborted) return null;
      try { const doc = await qqDocument(candidate); if (doc) return doc; } catch { /* Try another verified release. */ }
    }
    if (controller.signal.aborted) return null;
    try {
      const search = await request(`https://music.163.com/api/search/get?s=${query}&type=1&limit=10&offset=0`, "netease");
      const rows = Array.isArray(search?.result?.songs) ? search.result.songs : [];
      const candidates = matchingLyricTracks(track, rows.flatMap((row: any): Candidate[] =>
        row && /^\d+$/.test(String(row.id)) && typeof row.name === "string" ? [{ id: String(row.id), title: row.name,
          artists: Array.isArray(row.artists) ? row.artists.flatMap((s: any) => typeof s?.name === "string" ? [s.name] : []) : [], album: typeof row.album?.name === "string" ? row.album.name : "", durationMs: Number(row.duration) }] : []));
      for (const candidate of candidates) {
        if (controller.signal.aborted) return null;
        try {
          const data = await request(`https://music.163.com/api/song/lyric/v1?id=${candidate.id}&lv=-1&tv=-1&rv=-1&yv=-1`, "netease");
          if (data?.code !== 200 || typeof data?.yrc?.lyric !== "string" || !data.yrc.lyric) continue;
          const doc = parseLyrics({ text: data.yrc.lyric, format: "yrc", source: "online", provider: "netease", name: track.title + ".yrc" });
          if (!wordTimed(doc, track.durationMs)) continue;
          options.onWordsReady?.({ ...doc, lines: doc.lines.map(line => ({ ...line })) });
          for (const [key, kind] of [["tlyric", "translation"], ["romalrc", "romanization"]] as const) {
            if (typeof data[key]?.lyric === "string") {
              try { annotate(doc, parseLyrics({ text: data[key].lyric }).lines.map(line => ({ ...line, syllables: "" })), kind); } catch { /* Keep original. */ }
            }
          }
          return controller.signal.aborted ? null : doc;
        } catch { /* A release without readable timing cannot hide later valid releases. */ }
      }
    } catch { /* Offline/unmatched songs keep their local lyrics. */ }
    return null;
  } finally { clearTimeout(timer); options.signal?.removeEventListener("abort", abort); }
}
