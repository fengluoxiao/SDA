let engine: typeof import("./vendor/lyric-identity") | undefined;
const helpers = () => engine ??= require("./vendor/lyric-identity");
import type { LyricDocument } from "./mobile-lyrics";

const kana = /[\p{Script=Hiragana}\p{Script=Katakana}]/u;
const han = /\p{Script=Han}/u;
const nfkc = (text: string) => typeof text.normalize === "function" ? text.normalize("NFKC") : text;
export const identityText = (text: string) => (han.test(text) ? helpers().simplify(nfkc(text)) : nfkc(text)).toLowerCase().replace(/[\p{P}\p{Z}\s]/gu, "");
const unaccented = (text: string) => (typeof text.normalize === "function" ? text.normalize("NFD") : text).replace(/\p{M}/gu, "");
const longVowels = (text: string) => text.replace(/ou|oo/g, "o").replace(/uu/g, "u").replace(/aa/g, "a").replace(/ii/g, "i").replace(/ee/g, "e");

/** Comparison keys only. Never rewrite the original lyric or its captions. */
function forms(text: string, japanese = false): string[] {
  const input = nfkc(text), base = identityText(input);
  const roman = identityText((kana.test(input) ? helpers().toRomaji(input) : input).replace(/ā/gi,"aa").replace(/ī/gi,"ii").replace(/ū/gi,"uu").replace(/ē/gi,"ee").replace(/ō/gi,"oo"));
  return [...new Set([base, roman, ...(japanese ? [longVowels(unaccented(roman))] : [])])];
}
export function lyricNamesEquivalent(a: string, b: string): boolean {
  if(a.length>500||b.length>500)return false;
  if (identityText(a) === identityText(b)) return true;
  if (!kana.test(nfkc(a)) && !kana.test(nfkc(b))) return false;
  return forms(a,true).some(value => forms(b,true).includes(value));
}
export function lyricArtistEquivalent(a: string, b: string, reference?: LyricDocument): boolean {
  if (a.length>200 || b.length>200) return false;
  if (lyricNamesEquivalent(a,b)) return true;
  // Japanese kanji are not Mandarin names. A Japanese reference disables the
  // Mandarin fallback; kana/romaji and explicit catalog aliases still work.
  const japanese = reference?.lines.some(line => kana.test(line.text)) ?? false;
  if (japanese || kana.test(nfkc(a)) || kana.test(nfkc(b))) return false;
  if (han.test(a) === han.test(b)) return false;
  const chinese = han.test(a) ? a : b, latin = han.test(a) ? b : a;
  return identityText(helpers().romanizeHan(helpers().simplify(nfkc(chinese)))) === identityText(unaccented(latin));
}
export function sameLyricEdition(a: string, b: string): boolean {
  const key = (text: string) => {
    const value = nfkc(text).toLowerCase(), flags: string[] = [];
    const segments=[...value.matchAll(/[([（]([^\])）]+)[\])）]/g)].map(match=>match[1]!);
    const tail=/(?:\s+|[-–—])((?:live|tv\s*(?:size|ver)|remaster(?:ed)?|remix|acoustic|instrumental|karaoke|cover|demo|short|radio\s+edit|off.?vocal)\b[^\n]*)$/.exec(value);
    if(tail)segments.push(tail[1]!);
    const local=/(现场|現場|演唱会|ライブ|伴奏|カラオケ|翻唱|カバー)(?:版)?$/.exec(value);if(local)segments.push(local[0]);
    if(/\bver\.(?:\s*[-–—])?$|\bversion$/.test(value))segments.push('ver.');
    const editions=segments.join(' ');
    const patterns: [string,RegExp][] = [["live",/\blive\b|现场|現場|演唱会|ライブ/],["tv",/\btv\s*(?:size|ver)|テレビサイズ/],
      ["remaster",/remaster/],["remix",/remix|混音/],["acoustic",/acoustic|アコースティック/],
      ["instrumental",/instrumental|karaoke|off.?vocal|伴奏|カラオケ/],["cover",/\bcover\b|翻唱|カバー/],
      ["demo",/\bdemo\b|デモ/],["short",/\bshort\b|\bradio\b|\bedit\b/],["version",/\bver\.|\bversion\b/]];
    for (const [name,pattern] of patterns) if (pattern.test(editions)) flags.push(name);
    for (const match of value.matchAll(/\b(?:pt|part|vol|volume)[.\s-]*(\d+|iv|iii|ii|i)\b/g)) {
      const n = ({i:"1",ii:"2",iii:"3",iv:"4"} as Record<string,string>)[match[1]!] ?? match[1]!; flags.push("part:"+n);
    }
    return flags.sort().join("|");
  };
  return key(a) === key(b);
}

const credit = /^(?:作词|作詞|作曲|编曲|編曲|制作|製作|词|詞|曲|lyricist|composer|written by|artist|title)\s*[:：]/i;
export function strongLyricReference(reference?: LyricDocument): boolean {
  if (!reference) return false;
  const lines = [...new Set(reference.lines.slice(0,64).filter(line=>line.text.length<=500&&!credit.test(line.text)).map(line=>identityText(line.text)).filter(text=>text.length>=5))];
  return lines.length>=6 && lines.reduce((n,text)=>n+text.length,0)>=60;
}
export function sameLyricContent(reference: LyricDocument | undefined, candidate: LyricDocument): boolean {
  if (!reference || !strongLyricReference(reference)) return false;
  const japanese = [...reference.lines,...candidate.lines].some(line=>kana.test(line.text));
  const original = candidate.lines.slice(0,300).map(line=>line.text).join("\n").slice(0,60000);
  const pronunciation = candidate.lines.slice(0,300).map(line=>line.romanization || "").join("\n").slice(0,60000);
  const streams = [...forms(original,japanese),...forms(pronunciation,japanese)];
  const seen = new Set<string>(); let total=0,matched=0,count=0;
  for (const line of reference.lines.slice(0,64)) {
    if (line.text.length>500 || credit.test(line.text)) continue;
    const variants = forms(line.text,japanese), text=variants[0]!;
    if (text.length<5 || seen.has(text)) continue;
    seen.add(text);total+=text.length;
    if (variants.some(value=>streams.some(stream=>stream.includes(value)))) { matched+=text.length;count++; }
  }
  return count>=6 && total>=60 && matched/total>=.75;
}
