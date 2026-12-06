import { parseLyrics, type LyricDocument } from "./mobile-lyrics";
import { qrcContent, qrcRows, qrcToLys, unpackQrc, type QrcRow } from "./qrc-lyrics";
import { identityText, lyricNamesEquivalent, lyricArtistEquivalent, sameLyricEdition, sameLyricContent, strongLyricReference } from "./lyric-identity";

export type LyricTrack = { title: string; artist: string; album?: string; durationMs: number };
type Candidate = { id: string; mid?: string; title: string; titleAliases?: string[]; artists: string[]; artistAliases?: string[]; album: string; durationMs: number };
type Options = { signal?: AbortSignal; fetcher?: typeof fetch; timeoutMs?: number; reference?: LyricDocument; onWordsReady?(document: LyricDocument): void };
const normalize = identityText;
const strings = (...values: unknown[]): string[] => values.flatMap(value=>typeof value==='string'?[value]:Array.isArray(value)?value.filter((item): item is string=>typeof item==='string'):[]).filter(value=>value.length<=500).slice(0,20);
const titleMatches = (track: LyricTrack,row: Candidate) => [row.title,...row.titleAliases??[]].some(name=>lyricNamesEquivalent(track.title,name));
const artistMatches = (track: LyricTrack,row: Candidate,reference?: LyricDocument) => [...row.artists,...row.artistAliases??[]].some(name=>lyricNamesEquivalent(track.artist,name)
  || strongLyricReference(reference) && lyricArtistEquivalent(track.artist,name,reference));
const qqRows = (search: any): Candidate[] => (Array.isArray(search?.data?.song?.list)?search.data.song.list:[]).flatMap((row: any): Candidate[] =>
 row && /^\d+$/.test(String(row.songid)) && /^[a-z\d]+$/i.test(row.songmid??'') && typeof row.songname==='string'?[{id:String(row.songid),mid:row.songmid,title:row.songname,
 titleAliases:strings(row.alias,row.alia,row.transname),artists:(Array.isArray(row.singer)?row.singer:[]).flatMap((s: any)=>strings(s?.name)),
 artistAliases:(Array.isArray(row.singer)?row.singer:[]).flatMap((s: any)=>strings(s?.alias,s?.aliases,s?.tns)),album:typeof row.albumname==='string'?row.albumname:'',durationMs:Number(row.interval)*1000}]:[]);
const netRows = (search: any): Candidate[] => (Array.isArray(search?.result?.songs)?search.result.songs:[]).flatMap((row: any): Candidate[] =>
 row && /^\d+$/.test(String(row.id)) && typeof row.name==='string'?[{id:String(row.id),title:row.name,titleAliases:strings(row.alias,row.alia,row.tns,row.transNames),
 artists:(Array.isArray(row.artists)?row.artists:[]).flatMap((s: any)=>strings(s?.name)),artistAliases:(Array.isArray(row.artists)?row.artists:[]).flatMap((s: any)=>strings(s?.alias,s?.aliases,s?.tns)),
 album:typeof row.album?.name==='string'?row.album.name:'',durationMs:Number(row.duration)}]:[]);

/** Exact title/artist and close duration are required; never substitute a live,
 * cover or different part solely because its search result is ranked first. */
export function matchingLyricTracks(track: LyricTrack, rows: Candidate[], reference?: LyricDocument): Candidate[] {
  if (!track.title.trim() || !track.artist.trim() || !Number.isFinite(track.durationMs) || track.durationMs <= 0) return [];
  const candidates = rows.filter(row => titleMatches(track,row) && artistMatches(track,row,reference) && sameLyricEdition(track.title,row.title)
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

/** Race verified words, never empty/unmatched responses. Each lane owns its
 * requests, and the first verified word document cancels the other lane. */
export async function fetchOnlineWordLyrics(track: LyricTrack, options: Options = {}): Promise<LyricDocument | null> {
  if (options.signal?.aborted) return null;
  const lanes = [new AbortController(), new AbortController()];
  let winner: number | undefined;
  const abort = () => { for (const lane of lanes) lane.abort(); };
  options.signal?.addEventListener("abort", abort);
  try {
    return await new Promise<LyricDocument | null>(resolve => {
      let remaining = 2;
      for (const [index, provider] of (["qq", "netease"] as const).entries()) {
        const lane = lanes[index]!;
        const accept = (doc: LyricDocument) => {
          if (lane.signal.aborted || options.signal?.aborted || winner !== undefined && winner !== index) return false;
          winner = index;
          lanes[1 - index]!.abort();
          return true;
        };
        void fetchOnlineWordLyricsLane(track, { ...options, signal: lane.signal, onWordsReady: doc => {
          if (accept(doc)) options.onWordsReady?.(doc);
        } }, provider).catch(() => null).then(doc => {
          if (doc && accept(doc)) resolve(doc);
          if (--remaining === 0) resolve(null);
        });
      }
    });
  } finally { abort(); options.signal?.removeEventListener("abort", abort); }
}

/** Search metadata only. An unavailable release is not the song. */
async function fetchOnlineWordLyricsLane(track: LyricTrack, options: Options, provider: "qq" | "netease"): Promise<LyricDocument | null> {
  if (!track.title?.trim() || !track.artist?.trim() || !Number.isFinite(track.durationMs) || track.durationMs <= 0 || options.signal?.aborted) return null;
  const fetcher = options.fetcher ?? globalThis.fetch;
  if (!fetcher) return null;
  const controller = new AbortController();
  const abort = () => controller.abort(); options.signal?.addEventListener("abort", abort);
  const timer = setTimeout(abort, options.timeoutMs ?? 30000);
  const query = encodeURIComponent(track.artist + " " + track.title);
  const requestOnce = async (url: string, provider: "qq" | "netease", body?: unknown, signal?: AbortSignal) => {
    if (controller.signal.aborted || signal?.aborted) throw Error("Lyric request cancelled");
    const attempt = new AbortController(), cancel = () => attempt.abort();
    controller.signal.addEventListener("abort", cancel);
    signal?.addEventListener("abort", cancel);
    const deadline = setTimeout(cancel, 8000);
    try {
      const response = await fetcher(url, { method: body ? "POST" : "GET", signal: attempt.signal,
        headers: { Referer: provider === "qq" ? "https://y.qq.com/" : "https://music.163.com/", ...(body ? { "Content-Type": "application/json" } : {}) },
        ...(body ? { body: JSON.stringify(body) } : {}) });
      if (controller.signal.aborted || attempt.signal.aborted) throw Error("Lyric request cancelled");
      if (!response.ok || Number(response.headers?.get("content-length")) > 1024 * 1024) throw Error("Lyric request failed");
      const text = await response.text();
      if (controller.signal.aborted || attempt.signal.aborted) throw Error("Lyric request cancelled");
      if (text.length > 1024 * 1024) throw Error("Lyric response too large");
      return JSON.parse(text);
    } finally { clearTimeout(deadline); controller.signal.removeEventListener("abort", cancel); signal?.removeEventListener("abort", cancel); }
  };
  const request = async (url: string, provider: "qq" | "netease", body?: unknown, signal?: AbortSignal) => {
    try { return await requestOnce(url, provider, body, signal); }
    catch (error) {
      const transient = error instanceof TypeError || error instanceof Error && error.name === "AbortError";
      if (!transient || controller.signal.aborted || signal?.aborted) throw error;
    }
    // A cellular handover can break the first connection. Retry once within
    // the provider deadline, with a fresh request and prompt cancellation.
    await new Promise<void>(resolve => {
      const finish = () => {
        clearTimeout(delay);
        controller.signal.removeEventListener("abort", finish);
        signal?.removeEventListener("abort", finish);
        resolve();
      };
      const delay = setTimeout(finish, 500);
      controller.signal.addEventListener("abort", finish);
      signal?.addEventListener("abort", finish);
      if (controller.signal.aborted || signal?.aborted) finish();
    });
    return requestOnce(url, provider, body, signal);
  };
  const qqDocument = async (candidate: Candidate, proof = false, publish = true): Promise<LyricDocument | null> => {
    const response = await request("https://u.y.qq.com/cgi-bin/musicu.fcg", "qq", {
      comm: { ct: 24, cv: 0, platform: "yqq.json" }, request: { module: "music.musichallSong.PlayLyricInfo", method: "GetPlayLyricInfo",
        param: { songID: Number(candidate.id), crypt: 0, qrc: 1, qrc_t: 0, trans: 1, roma: 1, type: 0, interval: Math.round(candidate.durationMs / 1000) } } });
    const data = response?.request?.data;
    if (response?.code !== 0 || response?.request?.code !== 0 || typeof data?.lyric !== "string") return null;
    const rows = qrcRows(await unpackQrc(data.lyric, controller.signal)), text = qrcToLys(rows);
    if (!text || controller.signal.aborted) return null;
    const doc = parseLyrics({ text, format: "lys", source: "online", provider: "qq", name: track.title + ".lys" });
    if (!wordTimed(doc, publish ? track.durationMs : candidate.durationMs)) return null;
    const early = !proof || sameLyricContent(options.reference,doc);
    if(early && publish) options.onWordsReady?.({ ...doc, lines: doc.lines.map(line => ({ ...line })) });
    for (const [key, kind] of [["trans", "translation"], ["roma", "romanization"]] as const) {
      if (typeof data[key] === "string" && data[key]) {
        try {
          const annotation = await unpackQrc(data[key], controller.signal), rows = qrcRows(annotation);
          annotate(doc, rows.length ? rows : parseLyrics({ text: qrcContent(annotation) }).lines.map(line => ({ ...line, syllables: "" })), kind);
        } catch { /* Optional annotations must not hide usable word timing. */ }
      }
    }
    if(proof && !sameLyricContent(options.reference,doc)) return null;
    if(!early && publish) options.onWordsReady?.({ ...doc, lines: doc.lines.map(line => ({ ...line })) });
    return controller.signal.aborted ? null : doc;
  };
  try {
    const hints: {provider:'qq'|'netease';candidate:Candidate}[]=[];
    const collect = (provider:'qq'|'netease',rows:Candidate[]) => {
      if(!strongLyricReference(options.reference))return;
      for(const candidate of rows.filter(row=>artistMatches(track,row,options.reference)&&sameLyricEdition(track.title,row.title)&&Number.isFinite(row.durationMs)&&Math.abs(row.durationMs-track.durationMs)<=5000&&!titleMatches(track,row))
        .sort((a,b)=>Math.abs(a.durationMs-track.durationMs)-Math.abs(b.durationMs-track.durationMs)).slice(0,2))
        if(!hints.some(h=>h.provider===provider&&h.candidate.id===candidate.id))hints.push({provider,candidate});
    };
    if (provider === "qq") {
    let qqCandidates: Candidate[] = [];
    for (const endpoint of ["search_for_qq_cp", "client_search_cp"]) {
      if (controller.signal.aborted) return null;
      try {
        const search = await request(`https://c.y.qq.com/soso/fcgi-bin/${endpoint}?format=json&w=${query}&p=1&n=10`, "qq");
        const rows=qqRows(search);collect('qq',rows);qqCandidates=matchingLyricTracks(track,rows,options.reference);
        if(Array.isArray(search?.data?.song?.list)) break;
      } catch { /* A broken legacy search endpoint cannot disable the provider. */ }
    }
    for (const candidate of qqCandidates) {
      if (controller.signal.aborted) return null;
      try { const proof=![...candidate.artists,...candidate.artistAliases??[]].some(name=>lyricNamesEquivalent(track.artist,name));const doc = await qqDocument(candidate,proof); if (doc) return doc; } catch { /* Try another verified release. */ }
    }
    }
    if (controller.signal.aborted) return null;
    if (provider === "netease") try {
      const search = await request(`https://music.163.com/api/search/get?s=${query}&type=1&limit=10&offset=0`, "netease");
      const rows=netRows(search);collect('netease',rows);const candidates=matchingLyricTracks(track,rows,options.reference);
      for (const candidate of candidates) {
        if (controller.signal.aborted) return null;
        try {
          const data = await request(`https://music.163.com/api/song/lyric/v1?id=${candidate.id}&lv=-1&tv=-1&rv=-1&yv=-1`, "netease");
          if (data?.code !== 200 || typeof data?.yrc?.lyric !== "string" || !data.yrc.lyric) continue;
          const doc = parseLyrics({ text: data.yrc.lyric, format: "yrc", source: "online", provider: "netease", name: track.title + ".yrc" });
          if (!wordTimed(doc, track.durationMs)) continue;
          const proof=![...candidate.artists,...candidate.artistAliases??[]].some(name=>lyricNamesEquivalent(track.artist,name));
          if(!proof) options.onWordsReady?.({ ...doc, lines: doc.lines.map(line => ({ ...line })) });
          for (const [key, kind] of [["tlyric", "translation"], ["romalrc", "romanization"]] as const) {
            if (typeof data[key]?.lyric === "string") {
              try { annotate(doc, parseLyrics({ text: data[key].lyric }).lines.map(line => ({ ...line, syllables: "" })), kind); } catch { /* Keep original. */ }
            }
          }
          if(proof&&!sameLyricContent(options.reference,doc))continue;
          if(proof)options.onWordsReady?.({...doc,lines:doc.lines.map(line=>({...line}))});
          return controller.signal.aborted ? null : doc;
        } catch { /* A release without readable timing cannot hide later valid releases. */ }
      }
    } catch { /* Offline/unmatched songs keep their local lyrics. */ }
    // Names differing by translation need actual lyric evidence, never a loose
    // title match. A wider duration is discovery-only; adoption stays at 1.5s.
    // Two bounded discoveries per provider; cancellation stops the losing lane.
    for(const hint of hints.slice(0,2)) {
      if(controller.signal.aborted)return null;
      const speculation = new AbortController();
      try {
        const candidate=hint.candidate;let evidence:LyricDocument|null=null;
        const artist=candidate.artists.find(name=>lyricArtistEquivalent(track.artist,name,options.reference))??candidate.artists[0];
        if(!artist)continue;
        const canonical={...track,title:candidate.title,artist};
        const searchCanonical = () => request(`https://c.y.qq.com/soso/fcgi-bin/search_for_qq_cp?format=json&w=${encodeURIComponent(artist+' '+candidate.title)}&p=1&n=10`,'qq',undefined,speculation.signal)
          .then(qqRows).catch(()=>[] as Candidate[]);
        // Metadata-only speculation overlaps proof retrieval. Wider-duration
        // hints cannot be adopted; their canonical catalog search can start now.
        // No resolved lyric is fetched/published until local evidence passes.
        const prefetched = Math.abs(candidate.durationMs-track.durationMs)>1500 ? searchCanonical() : undefined;
        if(hint.provider==='qq') evidence=await qqDocument(candidate,true,false);
        else {
          const data=await request(`https://music.163.com/api/song/lyric/v1?id=${candidate.id}&lv=-1&tv=-1&rv=-1&yv=-1`,'netease');
          const text=data?.yrc?.lyric||data?.lrc?.lyric;
          if(typeof text==='string'&&text){evidence=parseLyrics({text,source:'online',provider:'netease'});
            for(const [key,kind] of [['romalrc','romanization'],['tlyric','translation']] as const)
              if(typeof data?.[key]?.lyric==='string')try{annotate(evidence,parseLyrics({text:data[key].lyric}).lines.map(line=>({...line,syllables:''})),kind);}catch{/*Optional captions cannot discard valid originals.*/}}
        }
        if(!evidence||!sameLyricContent(options.reference,evidence))continue;
        if(Math.abs(candidate.durationMs-track.durationMs)<=1500&&wordTimed(evidence,track.durationMs)) {
          options.onWordsReady?.({...evidence,lines:evidence.lines.map(line=>({...line}))});return evidence;
        }
        for(const resolved of matchingLyricTracks(canonical,await(prefetched??searchCanonical()),options.reference)) {
          if(controller.signal.aborted)return null;
          try{const doc=await qqDocument(resolved,true);if(doc)return doc;}catch{/*Try a verified studio release.*/}
        }
      } catch { /* Unverified aliases never replace the local document. */ }
      finally { speculation.abort(); }
    }
    return null;
  } finally { clearTimeout(timer); controller.abort(); options.signal?.removeEventListener("abort", abort); }
}
