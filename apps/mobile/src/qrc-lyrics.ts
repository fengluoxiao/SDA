import { Unzlib } from "fflate";
import { decryptQrcBytes } from "./vendor/music-lib/qrc-des";
import { decodeLyricBytes } from "./embedded-lyrics";

const LIMIT = 2 * 1024 * 1024;
const entity = (text: string) => text.replace(/&(#x[\da-f]+|#\d+|amp|lt|gt|quot|apos);/gi, (all, name: string) => {
  const named: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };
  if (name[0] !== "#") return named[name.toLowerCase()] ?? all;
  const code = name[1]?.toLowerCase() === "x" ? parseInt(name.slice(2), 16) : parseInt(name.slice(1), 10);
  return code > 0 && code <= 0x10ffff && !(code >= 0xd800 && code <= 0xdfff) ? String.fromCodePoint(code) : "\ufffd";
});
export type QrcRow = { text: string; startMs: number; endMs: number; syllables: string };

/** Decode only the small lyric response, yielding during larger payloads.
 * No audio data, native helper or persistent files are involved. */
export async function unpackQrc(payload: string, signal?: AbortSignal): Promise<string> {
  if (payload.length > 256 * 1024) throw Error("Lyric response too large");
  if (!/^[\da-f]+$/i.test(payload)) return payload;
  if (!payload.length || payload.length % 16) throw Error("Invalid QRC response");
  const bytes = new Uint8Array(payload.length / 2);
  for (let i = 0; i < bytes.length; i++) bytes[i] = parseInt(payload.slice(i * 2, i * 2 + 2), 16);
  const chunks: Uint8Array[] = []; let size = 0;
  const unzip = new Unzlib(chunk => { size += chunk.length; if (size > LIMIT) throw Error("Lyric response too large"); chunks.push(chunk); });
  let sliceStarted = Date.now();
  for (let i = 0; i < bytes.length; i += 512) {
    if (signal?.aborted) throw Error("Lyric request cancelled");
    const end = Math.min(bytes.length, i + 512);
    unzip.push(decryptQrcBytes(bytes.subarray(i, end)), end === bytes.length);
    if (Date.now() - sliceStarted >= 4) { await new Promise<void>(resolve => setTimeout(resolve, 0)); sliceStarted = Date.now(); }
  }
  const result = new Uint8Array(size); let offset = 0;
  for (const chunk of chunks) { result.set(chunk, offset); offset += chunk.length; }
  return decodeLyricBytes(result);
}

export function qrcContent(text: string): string {
  if (text.length > LIMIT || /<!DOCTYPE|<!ENTITY/i.test(text)) throw Error("Invalid lyric XML");
  // Some provider QRC documents contain literal, unescaped quotes in the lyric
  // attribute. Its terminator is the next attribute/tag boundary, not that quote.
  const attribute = /\bLyricContent\s*=\s*(["'])([\s\S]*?)\1(?=\s*(?:\/?>|[\w:-]+\s*=))/i.exec(text);
  return attribute ? entity(attribute[2] ?? "") : text;
}
export function qrcRows(text: string): QrcRow[] {
  const body = qrcContent(text);
  const rows: QrcRow[] = [];
  for (const line of body.split(/\r?\n/)) {
    const match = /^\[(\d+),(\d+)\](.*)$/.exec(line.trim()); if (!match) continue;
    const startMs = Number(match[1]), endMs = startMs + Number(match[2]);
    if (!Number.isSafeInteger(endMs) || endMs < startMs) continue;
    const syllables = match[3]!, display = syllables.replace(/\(\d+,\d+\)/g, "");
    if (display.trim()) rows.push({ text: display, startMs, endMs, syllables });
  }
  return rows;
}

/** Accompanist's LYS parser consumes the same text(start,duration) syllables. */
export function qrcToLys(rows: QrcRow[]): string {
  return rows.filter(row => /\(\d+,\d+\)/.test(row.syllables)).map(row => "[0]" + row.syllables).join("\n");
}
