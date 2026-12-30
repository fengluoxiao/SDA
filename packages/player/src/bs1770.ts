/**
 * Incremental ITU-R BS.1770-4 integrated loudness (LKFS/LUFS).
 *
 * K-weighting follows the libebur128 analytic design of the two-stage
 * filter (high shelf + RLB high-pass), valid at arbitrary sample rates.
 * Blocks are 400 ms with a 100 ms hop; gating is the standard two-stage
 * absolute (−70 LUFS) / relative (ungated mean − 10 LU) gate.
 */

/** Channel weights per BS.1770-4 for the layouts this player can see. */
function channelWeights(count: number): readonly number[] {
  if (count <= 2) return new Array<number>(count).fill(1);
  // 5.1-style ordering (L R C LFE Ls Rs); LFE carries no loudness weight.
  const weights = new Array<number>(count).fill(1.41);
  weights[0] = 1;
  weights[1] = 1;
  if (count >= 4) weights[3] = 0;
  return weights;
}

class Biquad {
  private x1 = 0;
  private x2 = 0;
  private y1 = 0;
  private y2 = 0;
  constructor(private b0: number, private b1: number, private b2: number, private a1: number, private a2: number) {}

  process(input: Float32Array, output: Float32Array): void {
    const { b0, b1, b2, a1, a2 } = this;
    let x1 = this.x1;
    let x2 = this.x2;
    let y1 = this.y1;
    let y2 = this.y2;
    for (let i = 0; i < input.length; i++) {
      const x0 = input[i] ?? 0;
      const y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
      x2 = x1;
      x1 = x0;
      y2 = y1;
      y1 = y0;
      output[i] = y0;
    }
    this.x1 = x1;
    this.x2 = x2;
    this.y1 = y1;
    this.y2 = y2;
  }
}

/** libebur128 stage 1: high shelf (+4 dB toward Nyquist). */
function highShelf(sampleRate: number): Biquad {
  const f0 = 1681.974450955533;
  const gain = 3.999843853973347;
  const q = 0.7071752369554196;
  const k = Math.tan((Math.PI * f0) / sampleRate);
  const vh = Math.pow(10, gain / 20);
  const vb = Math.pow(vh, 0.4996667741545416);
  const a0 = 1 + k / q + k * k;
  return new Biquad(
    (vh + vb * k / q + k * k) / a0,
    (2 * (k * k - vh)) / a0,
    (vh - vb * k / q + k * k) / a0,
    (2 * (k * k - 1)) / a0,
    (1 - k / q + k * k) / a0,
  );
}

/** libebur128 stage 2: RLB high-pass (~38 Hz). */
function rlbHighPass(sampleRate: number): Biquad {
  const f0 = 38.13547087602444;
  const q = 0.5003270373238773;
  const k = Math.tan((Math.PI * f0) / sampleRate);
  const a0 = 1 + k / q + k * k;
  return new Biquad(1, -2, 1, (2 * (k * k - 1)) / a0, (1 - k / q + k * k) / a0);
}

export interface IntegratedLoudness {
  /** Gated integrated loudness in LUFS, or null while nothing passes the absolute gate. */
  integratedLufs: number | null;
  /** Completed 400 ms blocks above the absolute gate. */
  blocks: number;
  /** Maximum unweighted sample peak of the stereo master, in dBFS. */
  peakDbfs: number;
  /** Maximum inter-sample peak using the libebur128 49-tap interpolation, in dBTP. */
  truePeakDbtp: number;
}

/**
 * Streaming true-peak estimate matching libebur128's 49-tap Hanning-windowed
 * polyphase interpolator. BS.1770 workflows use 4x below 96 kHz and 2x below
 * 192 kHz; sample peaks are sufficient at higher rates.
 */
export class TruePeakMeter {
  private readonly factor: number;
  private readonly delay: number;
  private readonly filters: readonly { offset: number; coefficient: number }[][];
  private readonly history: Float32Array[];
  private write = 0;
  private peak = 0;

  constructor(sampleRate: number, channelCount: number) {
    this.factor = sampleRate < 96_000 ? 4 : sampleRate < 192_000 ? 2 : 1;
    this.delay = Math.ceil(49 / this.factor);
    this.history = Array.from({ length: channelCount }, () => new Float32Array(this.delay));
    this.filters = Array.from({ length: this.factor }, () => [] as { offset: number; coefficient: number }[]);
    for (let tap = 0; tap < 49; tap++) {
      const offset = tap - 24;
      let coefficient = offset === 0 ? 1 : Math.sin((offset * Math.PI) / this.factor) / ((offset * Math.PI) / this.factor);
      coefficient *= 0.5 * (1 - Math.cos((2 * Math.PI * tap) / 48));
      if (Math.abs(coefficient) > 1e-6) this.filters[tap % this.factor]!.push({
        offset: Math.floor(tap / this.factor),
        coefficient,
      });
    }
  }

  push(channels: readonly Float32Array[]): void {
    const samples = channels[0]?.length ?? 0;
    for (let sample = 0; sample < samples; sample++) {
      for (let channel = 0; channel < this.history.length; channel++) {
        const line = this.history[channel]!;
        const value = channels[channel]?.[sample] ?? 0;
        line[this.write] = value;
        for (const phase of this.filters) {
          let interpolated = 0;
          for (const { offset, coefficient } of phase) {
            const relative = this.write - offset;
            const index = relative < 0 ? relative + this.delay : relative;
            interpolated += line[index]! * coefficient;
          }
          this.peak = Math.max(this.peak, Math.abs(interpolated));
        }
      }
      if (++this.write === this.delay) this.write = 0;
    }
  }

  /** Finish only interpolation history, including the 192 kHz/1x tail. */
  finish(): number {
    this.push(this.history.map(() => new Float32Array(this.delay)));
    return this.dbtp();
  }

  dbtp(): number {
    return this.peak > 0 ? 20 * Math.log10(this.peak) : -Infinity;
  }
}

export class LoudnessMeter {
  private readonly weights: readonly number[];
  private readonly filters: readonly [Biquad, Biquad][];
  private readonly blockSamples: number;
  private readonly hopSamples: number;
  /** Ring accumulator for the current 400 ms block, per channel. */
  private readonly block: Float32Array[];
  private readonly scratch: Float32Array;
  private readonly truePeak: TruePeakMeter;
  private fill = 0;
  private samplePeak = 0;
  /** Mean-square energy per completed 400 ms block (sum over weighted channels). */
  private readonly blockEnergy: number[] = [];

  constructor(sampleRate: number, channelCount: number, weights?: readonly number[]) {
    if (weights && (weights.length !== channelCount || weights.some(w => !Number.isFinite(w) || w < 0))) {
      throw new Error("Invalid loudness channel weights");
    }
    this.weights = weights ? [...weights] : channelWeights(channelCount);
    this.filters = Array.from({ length: channelCount }, () => [highShelf(sampleRate), rlbHighPass(sampleRate)] as const);
    this.blockSamples = Math.round(sampleRate * 0.4);
    this.hopSamples = Math.round(sampleRate * 0.1);
    this.block = Array.from({ length: channelCount }, () => new Float32Array(this.blockSamples));
    this.scratch = new Float32Array(this.blockSamples);
    this.truePeak = new TruePeakMeter(sampleRate, channelCount);
  }

  /** Feed one frame of planar audio; all channels must share one length. */
  push(channels: readonly Float32Array[]): void {
    const first = channels[0];
    if (!first?.length) return;
    for (const channel of channels) for (const value of channel) this.samplePeak = Math.max(this.samplePeak, Math.abs(value));
    this.truePeak.push(channels);
    for (let offset = 0; offset < first.length;) {
      const take = Math.min(this.blockSamples - this.fill, first.length - offset);
      for (let ch = 0; ch < this.filters.length; ch++) {
        const input = channels[ch];
        const work = this.block[ch];
        const stages = this.filters[ch];
        if (!input || !work || !stages) continue;
        // Stage 1 into shared scratch, stage 2 appended at the open block tail.
        stages[0].process(input.subarray(offset, offset + take), this.scratch.subarray(0, take));
        stages[1].process(this.scratch.subarray(0, take), work.subarray(this.fill, this.fill + take));
      }
      offset += take;
      this.fill += take;
      if (this.fill < this.blockSamples) break;
      this.completeBlock();
      // The next block starts one hop later: drop the oldest 100 ms and keep
      // the freshest 300 ms of overlap.
      for (const work of this.block) work.copyWithin(0, this.hopSamples, this.blockSamples);
      this.fill = this.blockSamples - this.hopSamples;
    }
  }

  private completeBlock(): void {
    let energy = 0;
    for (let ch = 0; ch < this.filters.length; ch++) {
      const work = this.block[ch];
      if (!work) continue;
      let sum = 0;
      for (const sample of work) sum += sample * sample;
      energy += (this.weights[ch] ?? 1) * (sum / this.blockSamples);
    }
    this.blockEnergy.push(energy);
  }

  /** Drain interpolation lookahead without adding padded loudness blocks. */
  finish(): IntegratedLoudness {
    this.truePeak.finish();
    return this.integrated();
  }

  integrated(): IntegratedLoudness {
    const peakDbfs = this.samplePeak > 0 ? 20 * Math.log10(this.samplePeak) : -Infinity;
    const aboveAbsolute = this.blockEnergy.filter((energy) => energy > 0 && 10 * Math.log10(energy) > -69.309);
    if (aboveAbsolute.length === 0) return { integratedLufs: null, blocks: 0, peakDbfs, truePeakDbtp: this.truePeak.dbtp() };
    const ungatedMean = aboveAbsolute.reduce((a, b) => a + b, 0) / aboveAbsolute.length;
    const relativeGateLufs = -0.691 + 10 * Math.log10(ungatedMean) - 10;
    const aboveRelative = aboveAbsolute.filter(
      (energy) => -0.691 + 10 * Math.log10(energy) > relativeGateLufs,
    );
    const gatedMean = aboveRelative.reduce((a, b) => a + b, 0) / aboveRelative.length;
    return {
      integratedLufs: -0.691 + 10 * Math.log10(gatedMean),
      blocks: aboveAbsolute.length,
      peakDbfs,
      truePeakDbtp: this.truePeak.dbtp(),
    };
  }
}

/** One linked master gain. The -1 dBTP ceiling follows Apple Music's Atmos
 * delivery upper bound; it is a listening safety reference, not certification.
 * Apple Sound Check uses a -14 LUFS target; ordinary SDA balance uses -18. */
export function masterBalanceGainDb(
  integratedLufs: number,
  truePeakDbtp: number | null,
  targetLufs = -18,
): number {
  if (!Number.isFinite(integratedLufs)) return 0;
  const target = Math.max(-60, Math.min(60, targetLufs - integratedLufs));
  if (truePeakDbtp == null || !Number.isFinite(truePeakDbtp)) return Math.min(0, target);
  // Playback balancing is protective: a pseudo-upmix must never make a quiet
  // ALAC master louder than its source. The true-peak bound can only request
  // additional attenuation, never authorise positive programme gain.
  return Math.min(0, target, -1 - truePeakDbtp);
}
