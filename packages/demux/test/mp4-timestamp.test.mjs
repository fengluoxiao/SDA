import assert from "node:assert/strict";
import { mp4LoudnessIlst, mp4PacketTimestampMs, mp4TrackLoudnessUserData } from "../src/mp4.ts";

assert.equal(mp4PacketTimestampMs(48_000, undefined, 48_000), 1000);
assert.equal(mp4PacketTimestampMs(90_000, 90_000, 48_000), 1000);
assert.equal(mp4PacketTimestampMs(1, undefined, 0), 0);

const atom = (type, ...parts) => {
  const body = Buffer.concat(parts.map(part => Buffer.from(part)));
  const out = Buffer.alloc(8 + body.length);
  out.writeUInt32BE(out.length, 0);
  out.write(type, 4, "ascii");
  body.copy(out, 8);
  return out;
};
const field = (type, text) => atom(type, Buffer.alloc(4), Buffer.from(text));
const norm = atom("----", field("mean", "com.apple.iTunes"), field("name", "iTunNORM"), field("data", " 00000C44"));
const other = atom("----", field("mean", "com.apple.iTunes"), field("name", "LYRICIST"), field("data", "Artist"));
const artwork = atom("covr", atom("data", Buffer.alloc(256 * 1024)));
assert.deepEqual(Buffer.from(mp4LoudnessIlst(Buffer.concat([norm, other, artwork]))), norm,
  "only relevant, small freeform loudness metadata crosses into the decoder worker");

const tlouPayload = Buffer.from([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 193, 3]);
const tlou = atom("tlou", tlouPayload);
assert.deepEqual(Buffer.from(mp4TrackLoudnessUserData({ udta: { boxes: [{ type: "ludt", data: tlou }] } })),
  atom("ludt", tlou), "selected-track metadata retains the nested ludt/tlou atom contract");

console.log("MP4 packet timestamps retain the track clock when samples omit timescale");
