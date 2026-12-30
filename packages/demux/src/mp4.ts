/**
 * MP4 audio extraction via mp4box.js. Covers `ec-3` (E-AC-3 / JOC Atmos),
 * `ac-3`, and `mlpa` (TrueHD-in-MP4, rare). Samples arrive as raw access
 * units ready for @sda/core.
 */

// @ts-ignore — mp4box ships untyped CommonJS.
import MP4Box from "mp4box";

export interface EmbeddedCoverArt {
  bytes: Uint8Array;
  mimeType: "image/jpeg" | "image/png";
}

export interface Mp4AudioTrack {
  trackId: number;
  codec: string; // MP4 sample entry, e.g. "ec-3" or "alac"
  sampleRate: number;
  channels: number;
  /** Complete MP4 `alac` atom required before decoding ALAC packets. */
  decoderConfig?: Uint8Array;
  coverArt?: EmbeddedCoverArt;
  title?: string;
  artist?: string;
  album?: string;
  /** Movie duration from the container header (seconds), when known. */
  durationSec?: number;
  /** Small MP4 loudness boxes retained only until the decoder worker parses them. */
  sourceLoudnessMetadata?: { trackUserData: Uint8Array; itunesIlst: Uint8Array };
}

export interface Mp4Packet {
  trackId: number;
  timestampMs: number;
  data: Uint8Array;
}

/** MP4Box's extracted samples omit `timescale` in some builds. The track
 * header remains authoritative, so use it whenever a sample does not carry
 * its own valid clock. */
export function mp4PacketTimestampMs(cts: number, sampleTimescale: number | undefined, trackTimescale: number): number {
  const timescale = Number.isFinite(sampleTimescale) && sampleTimescale! > 0
    ? sampleTimescale!
    : trackTimescale;
  if (!Number.isFinite(cts) || !Number.isFinite(timescale) || timescale <= 0) return 0;
  return (cts / timescale) * 1000;
}

export interface Mp4DemuxerCallbacks {
  onTrack?: (track: Mp4AudioTrack) => void;
  onPacket?: (packet: Mp4Packet) => void;
  onError?: (message: string) => void;
}

const AUDIO_CODECS = new Set(["ec-3", "ac-3", "ac-4", "mlpa", "dtsc", "dtsh", "dtsl", "dtse"]);

/** MP4Box 0.5 preserves unknown MPEG-H audio entries as data, like ALAC. */
export function mpeghTracksFromMp4Box(file: any): Mp4AudioTrack[] {
  const result:Mp4AudioTrack[]=[];
  for(const trak of file.moov?.traks??[]) {
    const entry=trak.mdia?.minf?.stbl?.stsd?.entries?.[0];
    if(!['mha1','mhm1'].includes(entry?.type))continue;
    const data:Uint8Array=entry.data;
    let decoderConfig:Uint8Array|undefined;
    if(entry.mhaC?.data){const config:Uint8Array=entry.mhaC.data;
      if(config.length<5)throw Error('Truncated mhaC');
      const n=(config[3]!<<8)|config[4]!;
      if(n>config.length-5)throw Error('Truncated MPEG-H decoder configuration');
      decoderConfig=config.slice(5,5+n);
    }
    if(data)for(let p=20;p+8<=data.length;){const size=readU32(data,p);if(size<8||p+size>data.length)throw Error('Invalid MPEG-H sample entry box');
      if(atomType(data,p+4)==='mhaC'){
        if(size<13)throw Error('Truncated mhaC');
        const n=(data[p+11]!<<8)|data[p+12]!;
        if(p+13+n>p+size)throw Error('Truncated MPEG-H decoder configuration');
        decoderConfig=data.slice(p+13,p+13+n);
      }p+=size;
    }
    if(entry.type==='mha1'&&!decoderConfig?.length)throw Error('MPEG-H mha1 requires mhaC');
    const mdhd=trak.mdia.mdhd;
    result.push({trackId:trak.tkhd.track_id,codec:entry.type,sampleRate:entry.samplerate??(data?.length>=20?readU32(data,16)/65536:0),
      channels:entry.channel_count??0,decoderConfig,durationSec:mdhd?.duration/mdhd?.timescale});
  }
  return result;
}

/** AV3A is an unknown sample entry in mp4box 0.5, so it may be absent
 * from info.audioTracks. Its codec configuration is in each AV3A frame. */
export function av3aTracksFromMp4Box(file: any): Mp4AudioTrack[] {
  const tracks: Mp4AudioTrack[] = [];
  for (const trak of file.moov?.traks ?? []) {
    const entry = trak.mdia?.minf?.stbl?.stsd?.entries?.[0];
    if (entry?.type !== "av3a") continue;
    const data: Uint8Array | undefined = entry.data;
    const channels = entry.channel_count ?? (data && data.length >= 20 ? new DataView(data.buffer, data.byteOffset + 8, 2).getUint16(0) : 0);
    const sampleRate = entry.samplerate ?? (data && data.length >= 20 ? readU32(data, 16) / 65536 : 0);
    const mdhd = trak.mdia?.mdhd;
    if (!Number.isInteger(channels) || channels < 1 || channels > 16 || !Number.isFinite(sampleRate) || sampleRate <= 0) {
      throw new Error("Invalid Audio Vivid audio sample entry");
    }
    tracks.push({ trackId: trak.tkhd.track_id, codec: "av3a", sampleRate, channels,
      durationSec: mdhd?.timescale > 0 ? mdhd.duration / mdhd.timescale : undefined });
  }
  return tracks;
}

/** ISO BMFF supplies raw AC-4 AUs; add Annex G framing for the byte-stream decoder. */
export function ac4SyncFrame(payload: Uint8Array): Uint8Array {
  if (!payload.length || payload.length > 0xffffff) throw new Error("Invalid AC-4 MP4 access unit size");
  const extended = payload.length >= 0xffff;
  const frame = new Uint8Array(payload.length + (extended ? 7 : 4));
  frame[0] = 0xac; frame[1] = 0x40;
  if (extended) {
    frame[2] = 0xff; frame[3] = 0xff;
    frame[4] = payload.length >>> 16; frame[5] = payload.length >>> 8; frame[6] = payload.length;
  } else { frame[2] = payload.length >>> 8; frame[3] = payload.length; }
  frame.set(payload, extended ? 7 : 4);
  return frame;
}
/** Keep EC-3/JOC work bounded: 16 × 1536-sample AUs is about 512 ms at 48 kHz.
 * Large MP4Box extraction batches turn into long worker decode bursts and flood
 * the renderer with object PCM/event messages. */
export const MP4_EXTRACTION_BATCH_SAMPLES = 16;
const atomType = (bytes: Uint8Array, offset: number) => String.fromCharCode(...bytes.subarray(offset, offset + 4));

interface Mp4AlacEntry {
  type: "alac";
  data: Uint8Array;
}

interface Mp4AlacTrack {
  tkhd?: { track_id?: number };
  mdia?: {
    mdhd?: { duration?: number; timescale?: number };
    minf?: { stbl?: { stsd?: { entries?: Mp4AlacEntry[] } } };
  };
}

function readU32(bytes: Uint8Array, offset: number): number {
  return new DataView(bytes.buffer, bytes.byteOffset + offset, 4).getUint32(0);
}

const MAX_TRACK_LOUDNESS_BOX_BYTES = 16 * 1024;
const LOUDNESS_ILST_NAMES = new Set(["itunnorm", "replaygain_track_gain", "replaygain_reference_loudness"]);

function asBytes(value: unknown): Uint8Array | undefined {
  if (value instanceof Uint8Array) return value;
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  return undefined;
}

function serializeMp4Box(type: string, body: Uint8Array): Uint8Array {
  const bytes = new Uint8Array(body.length + 8);
  new DataView(bytes.buffer).setUint32(0, bytes.length);
  for (let i = 0; i < 4; i++) bytes[4 + i] = type.charCodeAt(i);
  bytes.set(body, 8);
  return bytes;
}

function joinBytes(parts: readonly Uint8Array[]): Uint8Array {
  const result = new Uint8Array(parts.reduce((length, part) => length + part.length, 0));
  let offset = 0;
  for (const part of parts) { result.set(part, offset); offset += part.length; }
  return result;
}

function readBoxRange(bytes: Uint8Array, offset: number): { size: number; type: string } | undefined {
  if (offset + 8 > bytes.length) return undefined;
  const size = readU32(bytes, offset);
  const type = atomType(bytes, offset + 4);
  if (size < 8 || size > bytes.length - offset) return undefined;
  return { size, type };
}

/** Keep only small iTunes freeform boxes relevant to the shared Rust parser. */
export function mp4LoudnessIlst(ilst?: Uint8Array): Uint8Array {
  if (!ilst) return new Uint8Array(0);
  const matches: Uint8Array[] = [];
  for (let offset = 0; offset < ilst.length;) {
    const entry = readBoxRange(ilst, offset);
    if (!entry) break;
    const end = offset + entry.size;
    if (entry.type === "----" && entry.size <= 4096) {
      let name: string | undefined;
      for (let child = offset + 8; child < end;) {
        const field = readBoxRange(ilst.subarray(0, end), child);
        if (!field) break;
        if (field.type === "name" && field.size >= 12) {
          name = new TextDecoder().decode(ilst.subarray(child + 12, child + field.size));
          break;
        }
        child += field.size;
      }
      if (name && LOUDNESS_ILST_NAMES.has(name.toLowerCase())) matches.push(ilst.subarray(offset, end));
    }
    offset = end;
  }
  const total = matches.reduce((length, entry) => length + entry.length, 0);
  return total <= MAX_TRACK_LOUDNESS_BOX_BYTES ? joinBytes(matches) : new Uint8Array(0);
}

/** Serialize only selected-track `ludt`/`tlou` payloads, not the whole track. */
export function mp4TrackLoudnessUserData(track: any): Uint8Array {
  const boxes: Uint8Array[] = [];
  let total = 0;
  for (const box of track?.udta?.boxes ?? []) {
    if (box?.type === "tlou") {
      const payload = asBytes(box.data);
      if (!payload || payload.length > 4096) continue;
      const serialized = serializeMp4Box("tlou", payload);
      if (total + serialized.length > MAX_TRACK_LOUDNESS_BOX_BYTES) break;
      boxes.push(serialized); total += serialized.length;
    } else if (box?.type === "ludt") {
      let payload = asBytes(box.data);
      if (!payload && Array.isArray(box.boxes)) {
        const tlouBoxes = box.boxes.flatMap((child: any) => {
          if (child?.type !== "tlou") return [];
          const childPayload = asBytes(child.data);
          return childPayload && childPayload.length <= 4096 ? [serializeMp4Box("tlou", childPayload)] : [];
        });
        if (tlouBoxes.length) payload = joinBytes(tlouBoxes);
      }
      if (!payload || payload.length > 4096) continue;
      const serialized = serializeMp4Box("ludt", payload);
      if (total + serialized.length > MAX_TRACK_LOUDNESS_BOX_BYTES) break;
      boxes.push(serialized); total += serialized.length;
    }
  }
  return joinBytes(boxes);
}

export function mp4SourceLoudnessMetadata(track: any, ilst?: Uint8Array): Mp4AudioTrack["sourceLoudnessMetadata"] {
  const trackUserData = mp4TrackLoudnessUserData(track);
  const itunesIlst = mp4LoudnessIlst(ilst);
  return trackUserData.length || itunesIlst.length ? { trackUserData, itunesIlst } : undefined;
}

/** mp4box 0.5 retains unknown ALAC sample-entry bytes but does not classify
 * `alac` as audio. Extract its QuickTime header and full nested codec atom. */
export function parseAlacSampleEntry(data: Uint8Array): { sampleRate: number; channels: number; decoderConfig: Uint8Array } | null {
  // AudioSampleEntry: 6 reserved bytes, data-reference index, then version
  // fields; channel count/sample size/sample rate are at 8/10/16.
  if (data.length < 28) return null;
  for (let offset = 20; offset + 8 <= data.length;) {
    const size = readU32(data, offset);
    if (size < 8 || offset + size > data.length) return null;
    if (atomType(data, offset + 4) === "alac") {
      // The 16.16 AudioSampleEntry field cannot represent 96/192 kHz;
      // files may put 1 Hz there. The decoder cookie is authoritative.
      if (size < 36) return null;
      const channels = data[offset + 21]!;
      const sampleRate = readU32(data, offset + 32);
      if (channels < 1 || sampleRate < 1) return null;
      return { sampleRate, channels, decoderConfig: data.slice(offset, offset + size) };
    }
    offset += size;
  }
  return null;
}

export function alacTrackFromMp4Box(file: { moov?: { traks?: Mp4AlacTrack[] } }): Mp4AudioTrack | null {
  for (const trak of file.moov?.traks ?? []) {
    const entry = trak.mdia?.minf?.stbl?.stsd?.entries?.[0];
    if (entry?.type !== "alac") continue;
    const parsed = parseAlacSampleEntry(entry.data);
    if (!parsed) return null;
    const track: Mp4AudioTrack = {
      trackId: trak.tkhd?.track_id ?? 0,
      codec: "alac",
      ...parsed,
    };
    const duration = trak.mdia?.mdhd?.duration;
    const timescale = trak.mdia?.mdhd?.timescale;
    if (duration && timescale && Number.isFinite(duration / timescale)) track.durationSec = duration / timescale;
    return track;
  }
  return null;
}

/** Read bounded UTF-8 iTunes text tags, including track and album artists. */
export function embeddedMusicTags(ilst?: Uint8Array): {title?:string;artist?:string;album?:string} {
  const tags: Record<string,string> = {};
  if (!ilst) return tags;
  const view = new DataView(ilst.buffer, ilst.byteOffset, ilst.byteLength);
  const names: Record<string,string> = {"©nam":"title","©ART":"artist","aART":"albumArtist","©alb":"album"};
  for (let offset=0; offset+8<=ilst.length;) {
    const size=view.getUint32(offset); if(size<8||size>ilst.length-offset)break;
    const name=names[atomType(ilst,offset+4)];
    if(name) for(let child=offset+8;child+16<=offset+size;) {
      const length=view.getUint32(child); if(length<16||length>offset+size-child)break;
      if(atomType(ilst,child+4)==="data"&&(view.getUint32(child+8)&0xffffff)===1) {
        tags[name]=new TextDecoder().decode(ilst.subarray(child+16,Math.min(child+length,child+16+8192))).replace(/\0/g,"").trim(); break;
      }
      child+=length;
    }
    offset+=size;
  }
  return {title:tags.title,artist:tags.artist||tags.albumArtist,album:tags.album};
}

/** Extract iTunes `covr` artwork from mp4box's unparsed `ilst` children. */
function embeddedCoverArt(file: { moov?: { udta?: { meta?: { ilst?: { data?: Uint8Array } } } } }): EmbeddedCoverArt | undefined {
  const ilst = file.moov?.udta?.meta?.ilst?.data;
  if (!ilst) return undefined;
  for (let offset = 0; offset + 8 <= ilst.length;) {
    const size = new DataView(ilst.buffer, ilst.byteOffset + offset, 4).getUint32(0);
    if (size < 16 || offset + size > ilst.length) break;
    if (atomType(ilst, offset + 4) === "covr") {
      const childOffset = offset + 8;
      const childSize = new DataView(ilst.buffer, ilst.byteOffset + childOffset, 4).getUint32(0);
      if (childSize >= 16 && childOffset + childSize <= offset + size && atomType(ilst, childOffset + 4) === "data") {
        const bytes = ilst.slice(childOffset + 16, childOffset + childSize);
        const jpeg = bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff;
        const png = bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47;
        if (jpeg || png) return { bytes, mimeType: jpeg ? "image/jpeg" : "image/png" };
      }
    }
    offset += size;
  }
  return undefined;
}

export class Mp4Demuxer {
  private file: ReturnType<typeof MP4Box.createFile>;
  private offset = 0;
  private wantedTrackId: number | null = null;
  private wantedCodec: string | null = null;
  private wantedTimescale = 0;
  /** MP4Box keeps sample payloads until this cursor is released. */
  private deliveredSamples = 0;
  private wantedSamples = 0;
  get extractionComplete(): boolean { return this.wantedSamples > 0 && this.deliveredSamples >= this.wantedSamples; }
  private cb: Mp4DemuxerCallbacks;

  constructor(cb: Mp4DemuxerCallbacks = {}) {
    this.cb = cb;
    this.file = MP4Box.createFile();
    this.file.onError = (e: unknown) => this.cb.onError?.(String(e));
    this.file.onReady = (info: { audioTracks: Array<{ id: number; codec: string; duration?: number; timescale?: number; movie_duration?: number; movie_timescale?: number; audio: { sample_rate: number; channel_count: number } }> }) => {
      const candidates: Mp4AudioTrack[] = [];
      candidates.push(...mpeghTracksFromMp4Box(this.file), ...av3aTracksFromMp4Box(this.file));
      const alac = alacTrackFromMp4Box(this.file as unknown as { moov?: { traks?: Mp4AlacTrack[] } });
      if (alac) candidates.push(alac);
      for (const t of info.audioTracks) {
        const codec = t.codec.split(".")[0]!;
        if (!AUDIO_CODECS.has(codec)) continue;
        const track: Mp4AudioTrack = {
          trackId: t.id,
          codec,
          sampleRate: t.audio.sample_rate,
          channels: t.audio.channel_count,
        };
        const dur = t.duration && t.timescale ? t.duration / t.timescale
          : t.movie_duration && t.movie_timescale ? t.movie_duration / t.movie_timescale
          : undefined;
        if (dur && Number.isFinite(dur)) track.durationSec = dur;
        candidates.push(track);
      }
      for (const track of candidates) {
        if (this.wantedTrackId !== null) break;
        Object.assign(track, embeddedMusicTags(this.file.moov?.udta?.meta?.ilst?.data));
        track.sourceLoudnessMetadata = mp4SourceLoudnessMetadata(
          this.file.getTrackById?.(track.trackId),
          this.file.moov?.udta?.meta?.ilst?.data,
        );
        const coverArt = embeddedCoverArt(this.file);
        if (coverArt) track.coverArt = coverArt;
        this.cb.onTrack?.(track);
        // Extract the first supported track only.
        if (this.wantedTrackId === null && track.trackId > 0) {
          this.wantedTrackId = track.trackId;
          this.wantedCodec = track.codec;
          const mp4Track = this.file.getTrackById?.(track.trackId) as { mdia?: { mdhd?: { timescale?: number } } } | undefined;
          this.wantedTimescale = mp4Track?.mdia?.mdhd?.timescale ?? track.sampleRate;
          this.wantedSamples = this.file.moov?.mvex ? 0 : (this.file.getTrackById?.(track.trackId) as {samples?: unknown[]})?.samples?.length ?? 0;
          this.file.setExtractionOptions(track.trackId, null, { nbSamples: MP4_EXTRACTION_BATCH_SAMPLES });
          this.file.start();
        }
      }
    };
    this.file.onSamples = (trackId: number, _user: unknown, samples: Array<{ cts: number; timescale: number; data: Uint8Array }>) => {
      for (const s of samples) {
        // MP4Box hands us a complete access unit per sample. Feed the decoder
        // exactly that payload — not the surrounding MP4 container bytes —
        // because the E-AC-3/JOC pipeline expects raw syncframes.
        this.cb.onPacket?.({
          trackId: this.wantedTrackId ?? 0,
          timestampMs: mp4PacketTimestampMs(s.cts, s.timescale, this.wantedTimescale),
          data: this.wantedCodec === "ac-4" ? ac4SyncFrame(s.data) : s.data,
        });
      }
      // onPacket consumes each access unit synchronously. Release only after
      // the whole callback has returned from that consumer so MP4Box can drop
      // compressed payloads instead of retaining the entire M4A/MP4 in memory.
      this.deliveredSamples += samples.length;
      this.file.releaseUsedSamples(trackId, this.deliveredSamples);
    };
  }

  static sniffs(bytes: Uint8Array): boolean {
    // .... ftyp
    return (
      bytes.length >= 8 &&
      bytes[4] === 0x66 && bytes[5] === 0x74 && bytes[6] === 0x79 && bytes[7] === 0x70
    );
  }

  push(chunk: Uint8Array, fileStart = this.offset): number | undefined {
    const buf = chunk.buffer.slice(chunk.byteOffset, chunk.byteOffset + chunk.byteLength) as ArrayBuffer & { fileStart: number };
    buf.fileStart = fileStart;
    this.offset = Math.max(this.offset, fileStart + chunk.byteLength);
    const next = this.file.appendBuffer(buf);
    return Number.isSafeInteger(next) && next >= 0 ? next : undefined;
  }

  flush(): void {
    this.file.flush();
  }
}
