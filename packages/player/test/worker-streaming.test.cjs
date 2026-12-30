const assert = require('node:assert/strict');
const vm = require('node:vm');
const esbuild = require('esbuild');

(async () => {
  const output = [];
  const probe = { emittedDuringDecode: false };
  const build = await esbuild.build({
    entryPoints: ['packages/player/src/decoder.worker.ts'], bundle: true,
    platform: 'node', format: 'cjs', write: false,
    plugins: [{ name: 'decoder-fixture', setup(b) {
      b.onResolve({filter:/\/(mpegh|iamf)\.js$/},a=>({path:a.path,namespace:'unused-codec'}));
      b.onLoad({filter:/.*/,namespace:'unused-codec'},()=>({contents:`
        export async function initMpegh() {} export async function initIamf() {}
        export function isMhas() { return false; } export function isIamf() { return false; }
        export class MpeghDecoder {} export class IamfDecoder {}
      `}));
      b.onResolve({ filter: /^@sda\/(core|demux)$/ }, a => ({ path: a.path, namespace: 'fixture' }));
      b.onLoad({ filter: /.*/, namespace: 'fixture' }, a => ({ contents: a.path.endsWith('core') ? `
        export async function initCore() {}
        export function mp4ProgrammeLoudnessFromMetadata(track, ilst) {
          globalThis.probe.loudnessMetadataParsed = [track.length, ilst.length];
          return -15.5;
        }
        export const decoderDiagnosticBuild = {};
        export function configureDecoderDiagnostics() {}
        export function drainDecoderCheckpoints() { return { events: [], dropped: 0 }; }
        export class SdaDecoder {
          frames = []; free() {} drainErrors() { return []; }
          static newForPlayback() { return new SdaDecoder(); }
          push(frame) { this.frames.push(frame); }
          nextFrame() { return this.frames.shift(); }
        }
      ` : `
        export function sniffContainer() { return 'mp4'; }
        export function createDemuxer(kind, cb) {
          return { flush() {}, push() {
            cb.onTrack({ codec: 'eac3', sampleRate: 48000, channels: 2, container: 'mp4',
              sourceLoudnessMetadata: { trackUserData: new Uint8Array([1, 2]), itunesIlst: new Uint8Array([3]) } });
            for (let i = 0; i < 2; i++) {
              cb.onPacket({ frames: [{ codec: 'eac3', sampleRate: 48000, samplePos: i * 1536,
                channels: [new Float32Array(1536)], labels: ['Obj_10'], rawBedLabels: [],
                objectChannels: i ? [] : [{ id: 10, channel: 0 }],
                events: [{ id: 10, samplePos: i * 1536, gainDb: -i, pos: [i, 0, 0], size: [0, 0, 0], hasPos: true }], programLoudness: null }] });
              if (!i) globalThis.probe.emittedDuringDecode = globalThis.output.some(x => x.type === 'frame');
            }
          } };
        }
      ` }));
    } }],
  });
  const self = { postMessage: message => output.push(message) };
  vm.runInNewContext(build.outputFiles[0].text, {
    self, output, probe, module: { exports: {} }, exports: {}, require, process, console, Float32Array,
    performance, setInterval: () => 0, clearInterval: () => {}, setTimeout, clearTimeout,
  });
  self.onmessage({ data: { type: 'open', codec: 'eac3', outputSampleRate: 48000 } });
  self.onmessage({ data: { type: 'push', chunk: new ArrayBuffer(16), sequence: 7 } });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(output.find(x => x.type === 'error'), undefined);
  assert.equal(probe.emittedDuringDecode, true, 'first PCM must leave before the next AU is decoded');
  const track = output.find(x => x.type === 'track').track;
  assert.equal(track.programmeLoudnessLufs, -15.5);
  assert.equal('sourceLoudnessMetadata' in track, false, 'raw MP4 metadata must stay in the decoder worker');
  assert.equal(probe.loudnessMetadataParsed[0], 2);
  assert.equal(probe.loudnessMetadataParsed[1], 1);
  const frames = output.filter(x => x.type === 'frame').map(x => x.frame);
  assert.deepEqual(frames.map(f => f.samplePos), [0, 1536]);
  assert.equal(frames[0].objectChannels[0].id, 10);
  assert.equal(frames[1].events[0].samplePos, 1536);
  assert.equal(output.at(-1).type, 'push-ack');
  assert.equal(output.at(-1).sequence, 7);
  console.log('Worker streams native-rate PCM during decode and preserves object clocks and ACK order');
})().catch(error => { console.error(error); process.exitCode = 1; });
