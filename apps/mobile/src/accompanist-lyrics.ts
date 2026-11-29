import { parseAccompanistLyrics } from "./vendor/accompanist-lyrics-core";
import type { LyricLine, LyricSource } from "./mobile-lyrics";

type Format = "lrc" | "yrc" | "krc" | "lys";
type CoreLine = { text: string; startMs: number; endMs: number; alignment?: string; vocal?: string;
  translation?: string; romanization?: string; words: { text: string; startMs: number; endMs: number }[]; background?: CoreLine[] };
const TIME = "(?:\\d+:){1,2}\\d+(?:[.,]\\d+)?";
const squareTags = () => new RegExp(`\\[(${TIME})\\]`, "g");
const angleTags = () => new RegExp(`<(${TIME})>`, "g");

function formatOf(text: string): Format | null {
  if (/^\s*\[\d+,\s*\d+\].*<\d+,\s*\d+,\s*\d+>/m.test(text)) return "krc";
  if (/^\s*\[\d+,\s*\d+\].*\(\d+,\s*\d+,\s*-?\d+\)/m.test(text)) return "yrc";
  if (/^\s*\[\d\].*\(\d+,\s*\d+\)/m.test(text)) return "lys";
  if (new RegExp(`<${TIME}>`).test(text) || /^\s*\[bg:/m.test(text)) return "lrc";
  // A timestamp after actual text is a word cue, not a repeated refrain cue.
  if (text.split(/\r?\n/).some(raw => {
    const tags = [...raw.matchAll(squareTags())];
    return tags.some((tag, index) => index > 0 && raw.slice(tags[index - 1]!.index! + tags[index - 1]![0].length, tag.index).trim());
  })) return "lrc";
  return null;
}

/** Keep SDA's zero-padding, comma and offset semantics at the upstream boundary. */
function normalizeLrcRow(raw: string, clock: (text: string) => number | null): string {
  const tags = [...raw.matchAll(squareTags())];
  const inline = tags.some((tag, index) => index > 0 && raw.slice(tags[index - 1]!.index! + tags[index - 1]![0].length, tag.index).trim());
  if (inline && tags[0]) {
    const first = tags[0];
    raw = raw.slice(0, first.index! + first[0].length) + raw.slice(first.index! + first[0].length).replace(squareTags(), "<$1>");
  }
  // A line cue also authors the onset of text before the first word cue.
  const leading = new RegExp(`^\\s*(?:\\[${TIME}\\])+\\s*`).exec(raw);
  if (leading && tags[0]) {
    let start = leading[0].length;
    start += /^v\d+\s*:\s*/.exec(raw.slice(start))?.[0].length ?? 0;
    const firstWord = new RegExp(`<${TIME}>`).exec(raw.slice(start));
    if (firstWord && raw.slice(start, start + firstWord.index).trim()) raw = raw.slice(0, start) + `<${tags[0][1]}>` + raw.slice(start);
  }
  const canonical = (tag: string, stamp: string) => {
    const ms = clock(stamp);
    if (ms === null) throw Error("Invalid lyric timestamp");
    return `${tag[0]}${Math.floor(ms / 60000)}:${((ms % 60000) / 1000).toFixed(3).padStart(6, "0")}${tag.at(-1)}`;
  };
  return raw.replace(squareTags(), canonical).replace(angleTags(), canonical);
}

/** Actual upstream parsers, adapted to SDA's shared phone/tablet lyric model.
 * No audio alignment, generated word timings, network fetch or persistent cache. */
export function parseAccompanistSource(source: LyricSource, clock: (text: string) => number | null, decode: (text: string) => string) {
  const format = formatOf(source.text);
  if (!format) return null;
  const offset = Number(/\[offset\s*:\s*([+-]?\d+)\]/i.exec(source.text)?.[1] ?? 0);
  const shift = (ms: number) => Math.max(0, ms - (Number.isFinite(offset) ? offset : 0));
  const convert = (raw: CoreLine): LyricLine | null => {
    if (typeof raw.text !== "string" || !Number.isFinite(raw.startMs) || !Number.isFinite(raw.endMs) || !Array.isArray(raw.words)) return null;
    const words = raw.words.filter(word => typeof word.text === "string" && Number.isFinite(word.startMs) && Number.isFinite(word.endMs) && word.endMs >= word.startMs)
      .map(word => ({ text: decode(word.text), startMs: shift(word.startMs), endMs: shift(word.endMs) }));
    let endMs = raw.endMs >= 2147483647 ? Infinity : shift(raw.endMs);
    // Enhanced LRC provides starts, not durations. Only a following authored cue
    // can bound its last word; the parser's zero-length placeholder cannot.
    if (format === "lrc" && words.length && words.at(-1)!.endMs === words.at(-1)!.startMs) {
      words.at(-1)!.endMs = Infinity; endMs = Infinity;
    }
    return { id: "", text: decode(raw.text).trim(), startMs: shift(raw.startMs), endMs, words,
      ...(raw.alignment === "End" ? { alignment: "right" as const } : raw.alignment === "Start" ? { alignment: "left" as const } : {}),
      ...(raw.vocal === "background" ? { vocal: "background" as const } : {}),
      ...(raw.translation ? { translation: decode(raw.translation) } : {}), ...(raw.romanization ? { romanization: decode(raw.romanization) } : {}),
      ...(raw.background?.length ? { background: raw.background.map(convert).filter((line): line is LyricLine => !!line) } : {}) };
  };
  const lines: LyricLine[] = [];
  const parse = (text: string) => {
    try {
      const rows: unknown = JSON.parse(parseAccompanistLyrics(text, format));
      if (!Array.isArray(rows)) return;
      for (const row of rows) { const line = convert(row); if (line) lines.push(line); }
    } catch { /* Optional malformed lyric rows must never stop music playback. */ }
  };
  if (format === "lrc") {
    // Parse a lead and its backing together. Separate main rows keep two voices
    // within 150ms from being mistaken for translations by upstream heuristics.
    let block = "";
    for (const raw of source.text.split(/\r?\n/)) {
      try {
        const row = normalizeLrcRow(raw, clock);
        if (/^\s*\[bg:/.test(row)) { block += "\n" + row; continue; }
        if (block) parse(block);
        block = row;
        const tags = [...row.matchAll(squareTags())];
        if (tags.length && !row.replace(squareTags(), "").trim()) {
          for (const tag of tags) { const start = clock(tag[1]!); if (start !== null) lines.push({ id: "", text: "", startMs: shift(start), endMs: Infinity, words: [] }); }
        }
      } catch { /* Invalid timestamps are skipped consistently with ordinary LRC. */ }
    }
    if (block) parse(block);
  } else parse(source.text);
  return lines.length ? { format, lines } : null;
}
